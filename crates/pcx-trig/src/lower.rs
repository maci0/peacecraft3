//! Editor trigger graph (`war3map.wtg` version 4 and version 7) to JASS source.
//!
//! The output follows the World Editor's generated layout (differential against the
//! `war3map.j` of the shipped maps, see `docs/re-notes/wtg-lowering.md`): a `globals` block,
//! `InitGlobals`, `InitCustomTriggers`, `RunInitializationTriggers`, and per
//! trigger an actions function, a conditions function when conditions exist,
//! an `InitTrig_` function and one wrapper per code or boolexpr parameter.
//! Function names come from `UI\TriggerData.txt` (`ScriptName` alias when
//! authored), preset code text from `[TriggerParams]`, and variable types from
//! `[TriggerTypes]`.
//!
//! Names starting `gg_` (trigger handles, map object globals) are passed
//! through. The map's own script declares object globals, so a lowered trigger
//! links only with them. User variables are `udg_` globals.
//!
//! Disabled triggers keep their `gg_trg_` declaration but emit no functions.
//! Comment triggers in version 7 are skipped.
//! Refused, failing the whole map with [`LowerError::Unsupported`]: names in
//! [`EDITOR_EXPANDED`] reached as calls (or in version 4, where child ECAs do
//! not exist), initially-off or run-on-initialization custom-text triggers, any
//! run-on-initialization trigger, and trigger names that collide after
//! sanitizing. Other custom-text triggers emit their WCT block verbatim.
//!
//! [`lower_v7`] additionally lowers the version-7 multi-action and compound
//! condition forms whose bodies live in `child_ecas`: `AndMultiple`,
//! `OrMultiple`, `IfThenElseMultiple`, `ForLoopAMultiple`, `ForLoopBMultiple`,
//! `ForLoopVarMultiple`, `ForForceMultiple`, and `ForGroupMultiple`.

use crate::catalog::{Catalog, Definition, Kind};
use crate::{Eca, EcaKind, Param, ParamKind, Sub, SubKind, Wct, Wtg, wct_wtg_violations, wtg_v7};
use pcx_script::Esc;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

const VARIABLE_PREFIX: &str = "udg_";
const TRIGGER_PREFIX: &str = "gg_trg_";
const INDENT: &str = "    ";
/// Deepest expression or statement nesting a trigger may have. Deeper input is refused,
/// which bounds the recursion and the size of the output.
const NESTING_LIMIT: usize = 64;
/// The event the editor realizes by running the trigger from `RunInitializationTriggers`.
const MAP_INITIALIZATION_EVENT: &str = "MapInitializationEvent";

/// Functions the World Editor expands into control flow or multi-action forms.
/// `emit_call` refuses every name here. Version-4 `Wtg` has no child ECAs, so
/// the `*Multiple` forms remain refused there; [`lower_v7`] lowers them when
/// they appear as ECAs with child records, while still refusing any call-shaped
/// occurrence (including call-shaped `ForLoopVar`). `ForLoopA`, `ForLoopB`,
/// `IfThenElse` and `ReturnAction` are lowered in `statement_at` and are not
/// listed.
const EDITOR_EXPANDED: [&str; 9] = [
    "AndMultiple",
    "OrMultiple",
    "IfThenElseMultiple",
    "ForLoopAMultiple",
    "ForLoopBMultiple",
    "ForLoopVarMultiple",
    "ForLoopVar",
    "ForForceMultiple",
    "ForGroupMultiple",
];

struct VarRef<'a> {
    name: &'a [u8],
    type_name: &'a [u8],
    is_array: bool,
    /// Version-7 WTG array size bound for `InitGlobals` loops; absent in version 4.
    array_size: Option<u32>,
    is_initialized: bool,
    initial_value: &'a [u8],
}

struct TriggerRef<'a> {
    name: &'a [u8],
    is_enabled: bool,
    is_custom: bool,
    is_initially_off: bool,
    run_on_init: bool,
    is_comment: bool,
    ecas: EcaSlice<'a>,
}

#[derive(Clone, Copy)]
enum EcaSlice<'a> {
    V4(&'a [Eca]),
    V7(&'a [wtg_v7::Eca]),
}

impl<'a> EcaSlice<'a> {
    fn is_empty(self) -> bool {
        match self {
            Self::V4(s) => s.is_empty(),
            Self::V7(s) => s.is_empty(),
        }
    }

    fn iter(self) -> EcaSliceIter<'a> {
        match self {
            Self::V4(s) => EcaSliceIter::V4(s.iter()),
            Self::V7(s) => EcaSliceIter::V7(s.iter()),
        }
    }
}

enum EcaSliceIter<'a> {
    V4(std::slice::Iter<'a, Eca>),
    V7(std::slice::Iter<'a, wtg_v7::Eca>),
}

impl<'a> Iterator for EcaSliceIter<'a> {
    type Item = EcaRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::V4(it) => it.next().map(EcaRef::V4),
            Self::V7(it) => it.next().map(EcaRef::V7),
        }
    }
}

#[derive(Clone, Copy)]
enum EcaRef<'a> {
    V4(&'a Eca),
    V7(&'a wtg_v7::Eca),
}

impl<'a> EcaRef<'a> {
    fn kind(self) -> EcaKind {
        match self {
            Self::V4(e) => e.kind,
            Self::V7(e) => match e.kind {
                wtg_v7::EcaKind::Event => EcaKind::Event,
                wtg_v7::EcaKind::Condition => EcaKind::Condition,
                wtg_v7::EcaKind::Action => EcaKind::Action,
            },
        }
    }

    fn group(self) -> Option<u32> {
        match self {
            Self::V4(_) => None,
            Self::V7(e) => e.group,
        }
    }

    fn name(self) -> &'a [u8] {
        match self {
            Self::V4(e) => &e.name,
            Self::V7(e) => &e.name,
        }
    }

    fn is_enabled(self) -> bool {
        match self {
            Self::V4(e) => e.is_enabled != 0,
            Self::V7(e) => e.is_enabled != 0,
        }
    }

    fn params(self) -> ParamSlice<'a> {
        match self {
            Self::V4(e) => ParamSlice::V4(&e.params),
            Self::V7(e) => ParamSlice::V7(&e.params),
        }
    }

    fn children(self) -> EcaSlice<'a> {
        match self {
            Self::V4(_) => EcaSlice::V4(&[]),
            Self::V7(e) => EcaSlice::V7(&e.child_ecas),
        }
    }

    fn has_children_field(self) -> bool {
        matches!(self, Self::V7(_))
    }
}

#[derive(Clone, Copy)]
enum ParamSlice<'a> {
    V4(&'a [Param]),
    V7(&'a [wtg_v7::Param]),
}

impl<'a> ParamSlice<'a> {
    fn len(self) -> usize {
        match self {
            Self::V4(s) => s.len(),
            Self::V7(s) => s.len(),
        }
    }

    fn is_empty(self) -> bool {
        self.len() == 0
    }

    fn iter(self) -> ParamSliceIter<'a> {
        match self {
            Self::V4(s) => ParamSliceIter::V4(s.iter()),
            Self::V7(s) => ParamSliceIter::V7(s.iter()),
        }
    }
}

enum ParamSliceIter<'a> {
    V4(std::slice::Iter<'a, Param>),
    V7(std::slice::Iter<'a, wtg_v7::Param>),
}

impl<'a> Iterator for ParamSliceIter<'a> {
    type Item = ParamRef<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::V4(it) => it.next().map(ParamRef::V4),
            Self::V7(it) => it.next().map(ParamRef::V7),
        }
    }
}

#[derive(Clone, Copy)]
enum ParamRef<'a> {
    V4(&'a Param),
    V7(&'a wtg_v7::Param),
}

impl<'a> ParamRef<'a> {
    fn kind(self) -> ParamKind {
        match self {
            Self::V4(p) => p.kind,
            Self::V7(p) => match p.kind {
                wtg_v7::ParamKind::Preset => ParamKind::Preset,
                wtg_v7::ParamKind::Variable => ParamKind::Variable,
                wtg_v7::ParamKind::Function => ParamKind::Function,
                wtg_v7::ParamKind::Str => ParamKind::Str,
            },
        }
    }

    fn value(self) -> &'a [u8] {
        match self {
            Self::V4(p) => &p.value,
            Self::V7(p) => &p.value,
        }
    }

    fn sub(self) -> Option<SubRef<'a>> {
        match self {
            Self::V4(p) => p.sub.as_ref().map(SubRef::from_v4),
            Self::V7(p) => p.sub.as_deref().map(SubRef::from_v7),
        }
    }

    fn array_index(self) -> Option<ParamRef<'a>> {
        match self {
            Self::V4(p) => p.array_index.as_deref().map(ParamRef::V4),
            Self::V7(p) => p.array_index.as_deref().map(ParamRef::V7),
        }
    }
}

#[derive(Clone, Copy)]
struct SubRef<'a> {
    kind: SubKind,
    name: &'a [u8],
    params: ParamSlice<'a>,
}

impl<'a> SubRef<'a> {
    fn from_v4(sub: &'a Sub) -> Self {
        Self {
            kind: sub.kind,
            name: &sub.name,
            params: ParamSlice::V4(&sub.params),
        }
    }

    fn from_v7(sub: &'a wtg_v7::Sub) -> Self {
        let kind = match sub.kind {
            wtg_v7::SubKind::WrappedCondition => SubKind::WrappedCondition,
            wtg_v7::SubKind::WrappedAction => SubKind::WrappedAction,
            wtg_v7::SubKind::NestedCall => SubKind::NestedCall,
        };
        Self {
            kind,
            name: &sub.name,
            params: ParamSlice::V7(&sub.params),
        }
    }
}

fn exact_params<'a, const N: usize>(params: ParamSlice<'a>) -> Option<[ParamRef<'a>; N]> {
    if params.len() != N {
        return None;
    }
    let mut out = Vec::with_capacity(N);
    for p in params.iter() {
        out.push(p);
    }
    out.try_into().ok()
}

/// Lowers version-4 `wtg` to JASS, using `catalog` for names, preset code text and variable types.
pub fn lower(wtg: &Wtg<'_>, wct: &Wct<'_>, catalog: &Catalog) -> Result<String, LowerError> {
    if let Some(violation) = wct_wtg_violations(wct, wtg).into_iter().next() {
        return Err(malformed("war3map.wct", violation));
    }
    let variables: Vec<VarRef<'_>> = wtg
        .variables()
        .iter()
        .map(|v| VarRef {
            name: &v.name,
            type_name: &v.type_name,
            is_array: v.is_array != 0,
            array_size: None,
            is_initialized: v.is_initialized != 0,
            initial_value: &v.initial_value,
        })
        .collect();
    let triggers: Vec<TriggerRef<'_>> = wtg
        .triggers()
        .iter()
        .map(|t| TriggerRef {
            name: &t.name,
            is_enabled: t.is_enabled != 0,
            is_custom: t.is_custom != 0,
            is_initially_off: t.is_initially_off != 0,
            run_on_init: t.run_on_init != 0,
            is_comment: false,
            ecas: EcaSlice::V4(&t.ecas),
        })
        .collect();
    lower_with_refs(&variables, &triggers, wct, catalog)
}

/// Lowers version-7 `wtg` (Frozen Throne trigger graphs with child ECAs) to JASS,
/// using `catalog` for names, preset code text, `ScriptName` aliases, and variable types.
pub fn lower_v7(
    wtg: &wtg_v7::WtgV7<'_>,
    wct: &Wct<'_>,
    catalog: &Catalog,
) -> Result<String, LowerError> {
    if let Some(violation) = wct_wtg_v7_violation(wct, wtg) {
        return Err(malformed("war3map.wct", violation));
    }
    let variables: Vec<VarRef<'_>> = wtg
        .variables()
        .iter()
        .map(|v| VarRef {
            name: &v.name,
            type_name: &v.type_name,
            is_array: v.is_array != 0,
            array_size: Some(v.array_size),
            is_initialized: v.is_initialized != 0,
            initial_value: &v.initial_value,
        })
        .collect();
    let triggers: Vec<TriggerRef<'_>> = wtg
        .triggers()
        .iter()
        .map(|t| TriggerRef {
            name: &t.name,
            is_enabled: t.is_enabled != 0,
            is_custom: t.is_custom != 0,
            is_initially_off: t.is_initially_off != 0,
            run_on_init: t.run_on_init != 0,
            is_comment: t.is_comment != 0,
            ecas: EcaSlice::V7(&t.ecas),
        })
        .collect();
    lower_with_refs(&variables, &triggers, wct, catalog)
}

fn wct_wtg_v7_violation(wct: &Wct<'_>, wtg: &wtg_v7::WtgV7<'_>) -> Option<String> {
    if wct.blocks().len() != wtg.triggers().len() {
        return Some(format!(
            "WCT has {} text blocks but the WTG has {} triggers",
            wct.blocks().len(),
            wtg.triggers().len()
        ));
    }
    for (i, (b, t)) in wct.blocks().iter().zip(wtg.triggers()).enumerate() {
        let custom = t.is_custom != 0;
        let nonempty = !b.text.is_empty();
        if custom != nonempty {
            return Some(format!(
                "trigger {i} {:?}: is_custom {} but the WCT text is {}",
                String::from_utf8_lossy(&t.name),
                t.is_custom,
                if nonempty { "non-empty" } else { "empty" }
            ));
        }
        if custom && !t.ecas.is_empty() {
            return Some(format!(
                "trigger {i} {:?} is custom text but carries {} ECAs",
                String::from_utf8_lossy(&t.name),
                t.ecas.len()
            ));
        }
    }
    None
}

fn lower_with_refs(
    vars: &[VarRef<'_>],
    triggers: &[TriggerRef<'_>],
    wct: &Wct<'_>,
    catalog: &Catalog,
) -> Result<String, LowerError> {
    let mut globals = String::new();
    let mut init_globals = String::new();
    let mut has_array_init_loop = false;
    let mut variables = BTreeMap::new();
    for variable in vars {
        let name = identifier(variable.name, "variable", "variable name")?;
        let context = format!("variable {name}");
        let type_name = text(variable.type_name, &context, "variable type")?;
        let jass_type = catalog.jass_type(type_name).ok_or_else(|| {
            malformed(
                &context,
                format!("type {type_name:?} has no [TriggerTypes] entry"),
            )
        })?;
        let array = if variable.is_array { "array " } else { "" };
        let _ = writeln!(
            globals,
            "{INDENT}{jass_type} {array}{VARIABLE_PREFIX}{name}"
        );
        let initial = match (
            variable.is_initialized,
            variable.is_array,
            variable.array_size,
        ) {
            (true, true, None) => return Err(unsupported(&context, "initialized array variable")),
            (true, _, _) => {
                let value = text(variable.initial_value, &context, "initial value")?;
                if value.is_empty() {
                    return Err(malformed(
                        &context,
                        "initialized variable without a value".into(),
                    ));
                }
                Some(initial_value(catalog, jass_type, value, &context)?)
            }
            (false, false, _) | (false, true, Some(_)) => match catalog.type_default(type_name) {
                Some(text) => Some(text.to_string()),
                // The editor writes an empty string into an uninitialized string global;
                // TriggerTypeDefaults has no string entry (measured on CreditMusic).
                None if jass_type == "string" => Some("\"\"".into()),
                None => None,
            },
            (false, true, None) => None,
        };
        if let Some(value) = initial {
            if variable.is_array {
                let size = variable.array_size.expect("checked array_size");
                if size > i32::MAX as u32 {
                    return Err(malformed(
                        &context,
                        format!("array size {size} exceeds signed 32-bit integer range"),
                    ));
                }
                has_array_init_loop = true;
                // Matches `World Editor.exe` 1.29.2.9231 (`0x538f8e..0x53909b`).
                let _ = writeln!(init_globals, "{INDENT}set i = 0");
                let _ = writeln!(init_globals, "{INDENT}loop");
                let _ = writeln!(init_globals, "{INDENT}{INDENT}exitwhen (i > {size})");
                let _ = writeln!(
                    init_globals,
                    "{INDENT}{INDENT}set {VARIABLE_PREFIX}{name}[i] = {value}"
                );
                let _ = writeln!(init_globals, "{INDENT}{INDENT}set i = i + 1");
                let _ = writeln!(init_globals, "{INDENT}endloop");
            } else {
                let _ = writeln!(
                    init_globals,
                    "{INDENT}set {VARIABLE_PREFIX}{name} = {value}"
                );
            }
        }
        variables.insert(name.to_string(), type_name.to_string());
    }
    if has_array_init_loop {
        init_globals.insert_str(0, "    local integer i = 0\n");
    }

    // Every non-comment trigger is declared, disabled ones included, as the editor does.
    let mut identifiers = BTreeSet::new();
    let mut trigger_globals = String::new();
    for trigger in triggers.iter().filter(|t| !t.is_comment) {
        let raw_name = text(trigger.name, "trigger", "trigger name")?;
        let id = trigger_id(raw_name);
        if id.is_empty() {
            return Err(malformed(
                raw_name,
                "trigger name produces an empty JASS identifier".into(),
            ));
        }
        if !identifiers.insert(id.clone()) {
            return Err(unsupported(
                &id,
                "trigger names that collide after sanitizing",
            ));
        }
        let _ = writeln!(trigger_globals, "{INDENT}trigger {TRIGGER_PREFIX}{id}");
    }
    globals.push_str(&trigger_globals);

    let mut functions = String::new();
    let mut init_calls = String::new();
    let mut run_on_init = String::new();
    for (index, trigger) in triggers
        .iter()
        .enumerate()
        .filter(|(_, t)| !t.is_comment && t.is_enabled)
    {
        if trigger.is_custom {
            let block = wct.blocks().get(index).ok_or_else(|| {
                malformed("war3map.wct", format!("no text block for trigger {index}"))
            })?;
            functions.push_str(&custom_text(trigger, &block.text)?);
            let id = trigger_id(text(trigger.name, "trigger", "trigger name")?);
            let _ = writeln!(init_calls, "{INDENT}call InitTrig_{id}()");
            // Matches `World Editor.exe` 1.29.2.9231 `0x53c950` -> `0x52aa70`:
            // an enabled, non-initially-off custom-text trigger with `run_on_init`
            // is called from `RunInitializationTriggers`.
            if trigger.run_on_init && !trigger.is_initially_off {
                let _ = writeln!(
                    run_on_init,
                    "{INDENT}call ConditionalTriggerExecute({TRIGGER_PREFIX}{id})"
                );
            }
            continue;
        }
        let mut lowerer = Lowerer {
            catalog,
            variables: &variables,
            trigger: String::new(),
            id: String::new(),
            wrappers: String::new(),
            wrapper_count: 0,
            depth: 0,
        };
        let lowered = lowerer.trigger(trigger)?;
        functions.push_str(&lowerer.wrappers);
        functions.push_str(&lowered.functions);
        let _ = writeln!(init_calls, "{INDENT}call InitTrig_{}()", lowered.id);
        // An initially-off map-initialization trigger is not run from the list (measured on
        // NightElf05 The Dragons, the only shipped case).
        if lowered.map_initialization && !trigger.is_initially_off {
            let _ = writeln!(
                run_on_init,
                "{INDENT}call ConditionalTriggerExecute({TRIGGER_PREFIX}{})",
                lowered.id
            );
        }
    }

    let mut out = String::new();
    if !globals.is_empty() {
        let _ = write!(out, "globals\n{globals}endglobals\n\n");
    }
    let _ = write!(
        out,
        "function InitGlobals takes nothing returns nothing\n{init_globals}endfunction\n\n"
    );
    out.push_str(&functions);
    let _ = write!(
        out,
        "function InitCustomTriggers takes nothing returns nothing\n{init_calls}endfunction\n\n"
    );
    let _ = write!(
        out,
        "function RunInitializationTriggers takes nothing returns nothing\n{run_on_init}endfunction\n"
    );
    Ok(out)
}

/// A refusal naming the trigger or variable and the construct not lowered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LowerError {
    #[error("{context}: {construct} is not lowered")]
    Unsupported { context: String, construct: String },
    #[error("{context}: {kind:?} {name:?} has no TriggerData definition")]
    UnknownDefinition {
        context: String,
        kind: Kind,
        name: String,
    },
    #[error("{context}: preset {key:?} has no [TriggerParams] code text")]
    UnknownPreset { context: String, key: String },
    #[error("{context}: {reason}")]
    Malformed { context: String, reason: String },
}

fn unsupported(context: &str, construct: &str) -> LowerError {
    LowerError::Unsupported {
        context: context.into(),
        construct: construct.into(),
    }
}

fn malformed(context: &str, reason: String) -> LowerError {
    LowerError::Malformed {
        context: context.into(),
        reason,
    }
}

fn text<'a>(bytes: &'a [u8], context: &str, what: &str) -> Result<&'a str, LowerError> {
    std::str::from_utf8(bytes).map_err(|_| malformed(context, format!("{what} is not UTF-8")))
}

/// A name the generated JASS can use as an identifier. GUI names are not
/// sanitized, so an unusable one is refused rather than rewritten.
fn identifier<'a>(bytes: &'a [u8], context: &str, what: &str) -> Result<&'a str, LowerError> {
    let name = text(bytes, context, what)?;
    let valid = name
        .bytes()
        .enumerate()
        .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()));
    if valid && !name.is_empty() {
        Ok(name)
    } else {
        Err(malformed(
            context,
            format!("{what} {name:?} is not a JASS identifier"),
        ))
    }
}

/// The editor's generated-name stem: every byte outside `[A-Za-z0-9]` becomes `_`.
fn trigger_id(name: &str) -> String {
    // Trailing whitespace is dropped; leading whitespace becomes `_`.
    name.trim_end()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// An initial value is a `[TriggerParams]` preset key (`UnitNull`, `Player03`), or a
/// literal of the variable's base type.
fn initial_value(
    catalog: &Catalog,
    jass_type: &str,
    value: &str,
    context: &str,
) -> Result<String, LowerError> {
    if let Some(code) = catalog.preset_code(value) {
        return Ok(
            match code.strip_prefix('`').and_then(|c| c.strip_suffix('`')) {
                Some(literal) => format!("\"{literal}\""),
                None => code.trim_matches('"').to_string(),
            },
        );
    }
    match jass_type {
        "integer" => integer_text(value)
            .ok_or_else(|| malformed(context, format!("integer initial value {value:?}"))),
        "real" => number_text(value)
            .ok_or_else(|| malformed(context, format!("numeric initial value {value:?}"))),
        "boolean" if matches!(value, "true" | "false") => Ok(value.to_string()),
        "boolean" => Err(malformed(
            context,
            format!("boolean initial value {value:?}"),
        )),
        "string" => Ok(string_text(value)),
        _ if value.is_empty() => Err(malformed(
            context,
            "initialized variable without a value".into(),
        )),
        _ => Ok(value.to_string()),
    }
}

/// A numeric literal: a finite decimal, or an object code written bare or quoted.
fn number_text(literal: &str) -> Option<String> {
    if literal.parse::<f64>().is_ok_and(f64::is_finite) {
        return Some(literal.to_string());
    }
    object_code_text(literal)
}

/// An integer literal: a signed decimal integer (no decimal point, exponent, or
/// leading `+`), or an object code written bare or quoted.
fn integer_text(literal: &str) -> Option<String> {
    let digits = literal.strip_prefix('-').unwrap_or(literal);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        return Some(literal.to_string());
    }
    object_code_text(literal)
}

fn object_code_text(literal: &str) -> Option<String> {
    let quoted_code = literal.len() == 6 && literal.starts_with('\'') && literal.ends_with('\'');
    if quoted_code {
        return Some(literal.to_string());
    }
    if literal.len() == 4 && literal.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Some(format!("'{literal}'"));
    }
    None
}

fn push_indented(out: &mut String, text: &str) {
    for line in text.lines() {
        let _ = writeln!(out, "{INDENT}{line}");
    }
}

/// A JASS string literal for decoded text. Each character the lexer defines an escape
/// for is written in that escape (`pcx_script::Esc`), so the output re-lexes to `value`.
fn string_text(value: &str) -> String {
    const ESCAPES: [Esc; 7] = [
        Esc::Quote,
        Esc::Backslash,
        Esc::Bsp,
        Esc::Tab,
        Esc::Cr,
        Esc::Nl,
        Esc::Ff,
    ];
    let mut out = String::from("\"");
    for c in value.chars() {
        match ESCAPES.into_iter().find(|e| e.decoded() == c) {
            Some(escape) => out.push_str(escape.spelling()),
            None => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A custom-text trigger's WCT block, which holds the editor's complete text for the
/// trigger: its actions function and `InitTrig_` function. The block carries one
/// NUL terminator inside its length; it is not part of the JASS.
fn custom_text(trigger: &TriggerRef<'_>, block: &[u8]) -> Result<String, LowerError> {
    let context = text(trigger.name, "trigger", "trigger name")?;
    if trigger.is_initially_off {
        return Err(unsupported(context, "initially-off custom text trigger"));
    }
    let body = block.strip_suffix(&[0]).unwrap_or(block);
    let mut jass = text(body, context, "custom text")?.to_string();
    if !jass.ends_with('\n') {
        jass.push('\n');
    }
    Ok(jass)
}

/// The functions one trigger lowers to, minus wrappers, which the caller emits first.
struct LoweredTrigger {
    id: String,
    functions: String,
    map_initialization: bool,
}

struct Lowerer<'c> {
    catalog: &'c Catalog,
    variables: &'c BTreeMap<String, String>,
    /// Context for error messages: the trigger name.
    trigger: String,
    /// Generated-name stem of the current trigger.
    id: String,
    /// Wrapper functions for code and boolexpr parameters of the current trigger.
    wrappers: String,
    wrapper_count: usize,
    /// Current expression or statement nesting, bounded by [`NESTING_LIMIT`].
    depth: usize,
}

impl Lowerer<'_> {
    fn descend(&mut self) -> Result<(), LowerError> {
        self.depth += 1;
        if self.depth > NESTING_LIMIT {
            return Err(malformed(
                &self.trigger,
                format!("nesting deeper than {NESTING_LIMIT}"),
            ));
        }
        Ok(())
    }
}

impl<'c> Lowerer<'c> {
    fn trigger(&mut self, trigger: &TriggerRef<'_>) -> Result<LoweredTrigger, LowerError> {
        self.trigger = text(trigger.name, "trigger", "trigger name")?.to_string();
        self.id = trigger_id(&self.trigger);
        let id = self.id.clone();
        if trigger.run_on_init {
            return Err(unsupported(&self.trigger, "run-on-initialization trigger"));
        }
        let mut events = Vec::new();
        let mut conditions = Vec::new();
        let mut actions = Vec::new();
        // Disabled ECAs are omitted from the editor output (measured on actions).
        for eca in trigger.ecas.iter().filter(|e| e.is_enabled()) {
            match eca.kind() {
                EcaKind::Event => events.push(eca),
                EcaKind::Condition => conditions.push(eca),
                EcaKind::Action => actions.push(eca),
            }
        }
        let map_initialization = events
            .iter()
            .any(|eca| eca.name() == MAP_INITIALIZATION_EVENT.as_bytes());
        if map_initialization && events.len() > 1 {
            return Err(unsupported(
                &self.trigger,
                "map initialization combined with other events",
            ));
        }
        events.retain(|eca| eca.name() != MAP_INITIALIZATION_EVENT.as_bytes());

        let trigger_global = format!("{TRIGGER_PREFIX}{id}");
        let mut init = format!("function InitTrig_{id} takes nothing returns nothing\n");
        let _ = writeln!(init, "{INDENT}set {trigger_global} = CreateTrigger()");
        if trigger.is_initially_off {
            let _ = writeln!(init, "{INDENT}call DisableTrigger({trigger_global})");
        }
        for eca in &events {
            let call = self.event_eca(*eca, &trigger_global)?;
            let _ = writeln!(init, "{INDENT}call {call}");
        }
        if !conditions.is_empty() {
            let _ = writeln!(
                init,
                "{INDENT}call TriggerAddCondition({trigger_global}, Condition(function Trig_{id}_Conditions))"
            );
        }
        let _ = writeln!(
            init,
            "{INDENT}call TriggerAddAction({trigger_global}, function Trig_{id}_Actions)"
        );
        init.push_str("endfunction\n\n");

        let mut functions = String::new();
        let mut body = String::new();
        for eca in &actions {
            let stmt = self.action_eca(*eca)?;
            push_indented(&mut body, &stmt);
        }
        let _ = write!(
            functions,
            "function Trig_{id}_Actions takes nothing returns nothing\n{body}endfunction\n\n"
        );
        if !conditions.is_empty() {
            let mut checks = String::new();
            for eca in &conditions {
                let expression = self.condition_eca(*eca)?;
                let _ = write!(
                    checks,
                    "{INDENT}if (not {expression}) then\n{INDENT}{INDENT}return false\n{INDENT}endif\n"
                );
            }
            let _ = write!(
                functions,
                "function Trig_{id}_Conditions takes nothing returns boolean\n{checks}{INDENT}return true\nendfunction\n\n"
            );
        }
        functions.push_str(&init);
        Ok(LoweredTrigger {
            id,
            functions,
            map_initialization,
        })
    }

    fn event_eca(&mut self, eca: EcaRef<'_>, trigger_global: &str) -> Result<String, LowerError> {
        let name = self.name(eca.name())?.to_string();
        if !eca.children().is_empty() {
            return Err(malformed(
                &self.trigger,
                format!("{name} has unexpected child ECAs"),
            ));
        }
        self.emit_call(&name, eca.params(), Kind::Event, Some(trigger_global))
    }

    fn action_eca(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        self.descend()?;
        let result = self.action_eca_at(eca);
        self.depth -= 1;
        result
    }

    fn action_eca_at(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        let name = self.name(eca.name())?.to_string();
        if eca.has_children_field() {
            return match name.as_str() {
                "IfThenElseMultiple" => self.if_then_else_multiple(eca),
                "ForLoopAMultiple" | "ForLoopBMultiple" => self.for_loop_multiple(&name, eca),
                "ForLoopVarMultiple" => self.for_loop_var_multiple(eca),
                "ForForceMultiple" | "ForGroupMultiple" => self.for_callback_multiple(&name, eca),
                _ => {
                    if !eca.children().is_empty() {
                        return Err(malformed(
                            &self.trigger,
                            format!("{name} has unexpected child ECAs"),
                        ));
                    }
                    self.statement_at(&name, eca.params())
                }
            };
        }
        self.statement_at(&name, eca.params())
    }

    fn condition_eca(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        self.descend()?;
        let result = self.condition_eca_at(eca);
        self.depth -= 1;
        result
    }

    fn condition_eca_at(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        let name = self.name(eca.name())?.to_string();
        if eca.has_children_field() {
            match name.as_str() {
                "AndMultiple" => return self.compound_condition_multiple(&name, eca, false),
                "OrMultiple" => return self.compound_condition_multiple(&name, eca, true),
                _ if !eca.children().is_empty() => {
                    return Err(malformed(
                        &self.trigger,
                        format!("{name} has unexpected child ECAs"),
                    ));
                }
                _ => {}
            }
        }
        self.emit_call(&name, eca.params(), Kind::Condition, None)
    }

    /// The statement for an action name with its parameters. Wrapped actions and
    /// branches take the same route, so no statement form escapes this dispatch.
    fn statement(&mut self, name: &str, params: ParamSlice<'_>) -> Result<String, LowerError> {
        self.descend()?;
        let result = self.statement_at(name, params);
        self.depth -= 1;
        result
    }

    fn statement_at(&mut self, name: &str, params: ParamSlice<'_>) -> Result<String, LowerError> {
        match name {
            "IfThenElse" => {
                self.definition(name, Kind::Action)?;
                self.if_then_else(params)
            }
            "ForLoopA" | "ForLoopB" => {
                self.definition(name, Kind::Action)?;
                self.for_loop(name, params)
            }
            "ForLoopVar" => {
                self.definition(name, Kind::Action)?;
                self.for_loop_var(params)
            }
            "ReturnAction" => {
                self.definition(name, Kind::Action)?;
                Ok("return".into())
            }
            "CommentString" => {
                self.definition(name, Kind::Action)?;
                let Some([comment]) = exact_params(params) else {
                    return Err(malformed(&self.trigger, "CommentString arity".into()));
                };
                if comment.kind() != ParamKind::Str {
                    return Err(malformed(
                        &self.trigger,
                        "CommentString text that is not a string".into(),
                    ));
                }
                // Blizzard.j defines CommentString as a stub that does nothing, and the
                // editor writes the same text as a `//` comment. Each line stays a comment.
                let text = text(comment.value(), &self.trigger, "comment")?;
                Ok(text
                    .split(['\r', '\n'])
                    .map(|line| format!("// {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            "CustomScriptCode" => {
                self.definition(name, Kind::Action)?;
                let Some([code]) = exact_params(params) else {
                    return Err(malformed(&self.trigger, "CustomScriptCode arity".into()));
                };
                if code.kind() != ParamKind::Str {
                    return Err(malformed(
                        &self.trigger,
                        "CustomScriptCode text that is not a string".into(),
                    ));
                }
                // The editor writes the authored code verbatim into the actions
                // function, so the stored string is emitted as JASS unchanged.
                let code = text(code.value(), &self.trigger, "custom script")?;
                Ok(code.to_string())
            }
            "SetVariable" => {
                self.definition(name, Kind::Action)?;
                let Some([target, value]) = exact_params(params) else {
                    return Err(malformed(&self.trigger, "SetVariable arity".into()));
                };
                if target.kind() != ParamKind::Variable {
                    return Err(unsupported(
                        &self.trigger,
                        "SetVariable target that is not a variable",
                    ));
                }
                let target_type = self.variable_type(target)?.to_string();
                let lhs = self.expression(target, "")?;
                let rhs = self.expression(value, &target_type)?;
                Ok(format!("set {lhs} = {rhs}"))
            }
            _ => Ok(format!(
                "call {}",
                self.emit_call(name, params, Kind::Action, None)?
            )),
        }
    }

    fn emit_call(
        &mut self,
        name: &str,
        params: ParamSlice<'_>,
        kind: Kind,
        leading: Option<&str>,
    ) -> Result<String, LowerError> {
        let definition = self.definition(name, kind)?;
        if EDITOR_EXPANDED.contains(&name) {
            return Err(unsupported(
                &self.trigger,
                &format!("editor-expanded {name}"),
            ));
        }
        let is_operator = definition.parameter_types.len() == 3
            && matches!(
                definition.parameter_types[1].as_str(),
                "ArithmeticOperator" | "ComparisonOperator" | "EqualNotEqualOperator"
            );
        if is_operator {
            // The middle parameter is the operator's code text, written infix.
            let Some([left, op, right]) = exact_params(params) else {
                return Err(malformed(&self.trigger, format!("{name} operator arity")));
            };
            let types = &definition.parameter_types;
            let left = self.expression(left, &types[0])?;
            let op = self.expression(op, "")?;
            let right = self.expression(right, &types[2])?;
            return Ok(format!("({left} {op} {right})"));
        }
        let callee = definition
            .script_name
            .as_deref()
            .unwrap_or(&definition.name);
        let mut arguments: Vec<String> = leading.map(String::from).into_iter().collect();
        for (index, param) in params.iter().enumerate() {
            let expected = definition
                .parameter_types
                .get(index)
                .map_or("", String::as_str);
            arguments.push(self.expression(param, expected)?);
        }
        Ok(format!("{callee}({})", arguments.join(", ")))
    }

    fn name<'a>(&self, bytes: &'a [u8]) -> Result<&'a str, LowerError> {
        text(bytes, &self.trigger, "ECA name")
    }

    /// The definition a name has in the table its record kind names.
    fn definition(&self, name: &str, kind: Kind) -> Result<&'c Definition, LowerError> {
        let catalog: &'c Catalog = self.catalog;
        catalog
            .get(kind, name)
            .ok_or_else(|| LowerError::UnknownDefinition {
                context: self.trigger.clone(),
                kind,
                name: name.into(),
            })
    }

    /// The first table that defines `name`, in the order given.
    fn resolve(&self, name: &str, kinds: [Kind; 2]) -> Result<Kind, LowerError> {
        kinds
            .into_iter()
            .find(|&kind| self.catalog.get(kind, name).is_some())
            .ok_or_else(|| LowerError::UnknownDefinition {
                context: self.trigger.clone(),
                kind: kinds[0],
                name: name.into(),
            })
    }

    /// The TriggerData type name of a declared variable.
    fn variable_type(&self, param: ParamRef<'_>) -> Result<&'c str, LowerError> {
        let name = identifier(param.value(), &self.trigger, "variable reference")?;
        self.variables
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| malformed(&self.trigger, format!("undeclared variable {name:?}")))
    }

    /// Lowers one parameter. `expected` is the TriggerData type the parameter
    /// takes (empty when none applies). The file stores numeric literals as
    /// string-kind values; they are written raw, and any other string is quoted.
    fn expression(&mut self, param: ParamRef<'_>, expected: &str) -> Result<String, LowerError> {
        self.descend()?;
        let result = self.expression_at(param, expected);
        self.depth -= 1;
        result
    }

    /// Lowers an integer loop-bound parameter, rejecting non-integer string
    /// literals and non-integer declared GUI variables.
    fn int_expression(&mut self, param: ParamRef<'_>, owner: &str) -> Result<String, LowerError> {
        self.descend()?;
        let result = self.int_expression_at(param, owner);
        self.depth -= 1;
        result
    }

    fn int_expression_at(
        &mut self,
        param: ParamRef<'_>,
        owner: &str,
    ) -> Result<String, LowerError> {
        match param.kind() {
            ParamKind::Str => {
                let literal = text(param.value(), &self.trigger, "integer literal")?;
                integer_text(literal)
                    .ok_or_else(|| malformed(&self.trigger, format!("integer literal {literal:?}")))
            }
            ParamKind::Variable => {
                let name = identifier(param.value(), &self.trigger, "variable reference")?;
                if !name.starts_with("gg_") {
                    let var_type = self.variable_type(param)?;
                    if self.catalog.jass_type(var_type) != Some("integer") {
                        return Err(unsupported(
                            &self.trigger,
                            &format!("{owner} bound that is not an integer variable"),
                        ));
                    }
                }
                self.expression_at(param, "integer")
            }
            _ => self.expression_at(param, "integer"),
        }
    }

    fn expression_at(&mut self, param: ParamRef<'_>, expected: &str) -> Result<String, LowerError> {
        match param.kind() {
            ParamKind::Preset => {
                let key = text(param.value(), &self.trigger, "preset key")?;
                let code =
                    self.catalog
                        .preset_code(key)
                        .ok_or_else(|| LowerError::UnknownPreset {
                            context: self.trigger.clone(),
                            key: key.into(),
                        })?;
                // Backquoted code text is a string literal; double quotes delimit
                // the code text itself (operators such as `"=="`).
                if let Some(literal) = code.strip_prefix('`').and_then(|c| c.strip_suffix('`')) {
                    return Ok(format!("\"{literal}\""));
                }
                Ok(code.trim_matches('"').to_string())
            }
            ParamKind::Variable => {
                let name = identifier(param.value(), &self.trigger, "variable reference")?;
                let base = if name.starts_with("gg_") {
                    name.to_string()
                } else {
                    self.variable_type(param)?;
                    format!("{VARIABLE_PREFIX}{name}")
                };
                if expected.starts_with("VarAsString") {
                    if param.array_index().is_some() {
                        return Err(unsupported(
                            &self.trigger,
                            "array variable named as a string",
                        ));
                    }
                    return Ok(format!("\"{base}\""));
                }
                match param.array_index() {
                    Some(index) => Ok(format!("{base}[{}]", self.expression(index, "integer")?)),
                    None => Ok(base),
                }
            }
            ParamKind::Str => {
                let literal = text(param.value(), &self.trigger, "string")?;
                match self.catalog.jass_type(expected) {
                    Some("integer" | "real") => self.number_literal(literal),
                    Some("boolean") if matches!(literal, "true" | "false") => {
                        Ok(literal.to_string())
                    }
                    Some("boolean") => Err(malformed(
                        &self.trigger,
                        format!("boolean literal {literal:?}"),
                    )),
                    _ => Ok(string_text(literal)),
                }
            }
            ParamKind::Function => {
                if param.array_index().is_some() {
                    return Err(malformed(
                        &self.trigger,
                        "array index on a function parameter".into(),
                    ));
                }
                let sub = param.sub().ok_or_else(|| {
                    malformed(
                        &self.trigger,
                        "function parameter without a sub-record".into(),
                    )
                })?;
                self.function_parameter(sub, expected)
            }
        }
    }

    fn function_parameter(
        &mut self,
        sub: SubRef<'_>,
        expected: &str,
    ) -> Result<String, LowerError> {
        let name = self.name(sub.name)?.to_string();
        match sub.kind {
            SubKind::NestedCall => {
                let kind = self.resolve(&name, [Kind::Call, Kind::Condition])?;
                self.emit_call(&name, sub.params, kind, None)
            }
            SubKind::WrappedCondition => {
                let kind = self.resolve(&name, [Kind::Condition, Kind::Call])?;
                let expression = self.emit_call(&name, sub.params, kind, None)?;
                let function = self.wrapper('C', "boolean", &format!("return {expression}"));
                // A boolcall parameter takes the boolean value; a boolexpr takes a condition handle.
                if expected == "boolcall" {
                    Ok(format!("{function}()"))
                } else {
                    Ok(format!("Condition(function {function})"))
                }
            }
            SubKind::WrappedAction => {
                let statement = self.statement(&name, sub.params)?;
                let function = self.wrapper('A', "nothing", &statement);
                Ok(format!("function {function}"))
            }
        }
    }

    /// `AndMultiple` or `OrMultiple`: all children in group 0 are conditions,
    /// lowered into a boolean wrapper function called as `Trig_<id>_FuncNNNC()`.
    fn compound_condition_multiple(
        &mut self,
        name: &str,
        eca: EcaRef<'_>,
        is_or: bool,
    ) -> Result<String, LowerError> {
        self.definition(name, Kind::Condition)?;
        if !eca.params().is_empty() {
            return Err(malformed(&self.trigger, format!("{name} arity")));
        }
        let body = self.condition_children_body(name, eca.children(), 0, is_or)?;
        let function = self.wrapper('C', "boolean", &body);
        Ok(format!("{function}()"))
    }

    /// Builds the body of a boolean wrapper for a sequence of child conditions.
    /// Nested condition wrappers are emitted before this function's caller so
    /// every wrapper is declared before use.
    fn condition_children_body(
        &mut self,
        parent_name: &str,
        children: EcaSlice<'_>,
        expected_group: u32,
        is_or: bool,
    ) -> Result<String, LowerError> {
        let mut checks = String::new();
        for child in children.iter() {
            if child.group() != Some(expected_group) {
                return Err(malformed(
                    &self.trigger,
                    format!(
                        "{parent_name} child ECA has unexpected group {:?}",
                        child.group()
                    ),
                ));
            }
            if child.kind() != EcaKind::Condition {
                return Err(malformed(
                    &self.trigger,
                    format!("{parent_name} child ECA must be a condition"),
                ));
            }
            if !child.is_enabled() {
                continue;
            }
            let expression = self.condition_eca(child)?;
            if is_or {
                let _ = write!(
                    checks,
                    "if ({expression}) then\n{INDENT}return true\nendif\n"
                );
            } else {
                let _ = write!(
                    checks,
                    "if (not {expression}) then\n{INDENT}return false\nendif\n"
                );
            }
        }
        checks.push_str(if is_or { "return false" } else { "return true" });
        Ok(checks)
    }

    /// `IfThenElseMultiple`: group 0 holds conditions wrapped into a boolean
    /// function, group 1 holds THEN actions, and group 2 holds ELSE actions.
    fn if_then_else_multiple(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        self.definition("IfThenElseMultiple", Kind::Action)?;
        if !eca.params().is_empty() {
            return Err(malformed(&self.trigger, "IfThenElseMultiple arity".into()));
        }
        let mut conds = Vec::new();
        let mut then_actions = Vec::new();
        let mut else_actions = Vec::new();
        for child in eca.children().iter() {
            match (child.group(), child.kind()) {
                (Some(0), EcaKind::Condition) => {
                    if child.is_enabled() {
                        conds.push(child);
                    }
                }
                (Some(1), EcaKind::Action) => {
                    if child.is_enabled() {
                        then_actions.push(child);
                    }
                }
                (Some(2), EcaKind::Action) => {
                    if child.is_enabled() {
                        else_actions.push(child);
                    }
                }
                (group, kind) => {
                    return Err(malformed(
                        &self.trigger,
                        format!(
                            "IfThenElseMultiple child ECA has invalid group {group:?} / kind {kind:?}"
                        ),
                    ));
                }
            }
        }
        let mut cond_body = String::new();
        for child in conds {
            let expression = self.condition_eca(child)?;
            let _ = write!(
                cond_body,
                "if (not {expression}) then\n{INDENT}return false\nendif\n"
            );
        }
        cond_body.push_str("return true");
        let cond_fn = self.wrapper('C', "boolean", &cond_body);

        let mut out = format!("if ({cond_fn}()) then\n");
        for child in then_actions {
            let stmt = self.action_eca(child)?;
            push_indented(&mut out, &stmt);
        }
        out.push_str("else\n");
        for child in else_actions {
            let stmt = self.action_eca(child)?;
            push_indented(&mut out, &stmt);
        }
        out.push_str("endif");
        Ok(out)
    }

    /// `IfThenElse` with a wrapped condition and one wrapped action per branch. The
    /// condition is a boolean wrapper called from the `if`, as the editor writes it.
    fn if_then_else(&mut self, params: ParamSlice<'_>) -> Result<String, LowerError> {
        let Some([condition, then_branch, else_branch]) = exact_params(params) else {
            return Err(malformed(&self.trigger, "IfThenElse arity".into()));
        };
        let sub = match condition.sub() {
            Some(sub)
                if condition.kind() == ParamKind::Function
                    && sub.kind == SubKind::WrappedCondition =>
            {
                sub
            }
            _ => {
                return Err(unsupported(
                    &self.trigger,
                    "IfThenElse condition that is not a wrapped condition",
                ));
            }
        };
        let name = self.name(sub.name)?.to_string();
        let kind = self.resolve(&name, [Kind::Condition, Kind::Call])?;
        let expression = self.emit_call(&name, sub.params, kind, None)?;
        let function = self.wrapper('C', "boolean", &format!("return {expression}"));
        let then_statement = self.branch(then_branch)?;
        let else_statement = self.branch(else_branch)?;
        let mut out = format!("if ({function}()) then\n");
        push_indented(&mut out, &then_statement);
        out.push_str("else\n");
        push_indented(&mut out, &else_statement);
        out.push_str("endif");
        Ok(out)
    }

    fn loop_letter(name: &str) -> Result<&'static str, LowerError> {
        match name {
            "ForLoopA" | "ForLoopAMultiple" => Ok("A"),
            "ForLoopB" | "ForLoopBMultiple" => Ok("B"),
            _ => Err(malformed(name, format!("unknown loop action {name:?}"))),
        }
    }

    fn action_children(
        &mut self,
        parent_name: &str,
        children: EcaSlice<'_>,
    ) -> Result<Vec<String>, LowerError> {
        let mut stmts = Vec::new();
        for child in children.iter() {
            if child.group() != Some(0) {
                return Err(malformed(
                    &self.trigger,
                    format!(
                        "{parent_name} child ECA has unexpected group {:?}",
                        child.group()
                    ),
                ));
            }
            if child.kind() != EcaKind::Action {
                return Err(malformed(
                    &self.trigger,
                    format!("{parent_name} child ECA must be an action"),
                ));
            }
            if !child.is_enabled() {
                continue;
            }
            stmts.push(self.action_eca(child)?);
        }
        Ok(stmts)
    }

    /// `ForLoopA` or `ForLoopB`: the index and end globals come from Blizzard.j,
    /// and the body statement reads the index through its own nested call.
    fn for_loop(&mut self, name: &str, params: ParamSlice<'_>) -> Result<String, LowerError> {
        let Some([start, end, body]) = exact_params(params) else {
            return Err(malformed(&self.trigger, format!("{name} arity")));
        };
        let letter = Self::loop_letter(name)?;
        let index = format!("bj_forLoop{letter}Index");
        let end_index = format!("bj_forLoop{letter}IndexEnd");
        let start = self.int_expression(start, name)?;
        let end = self.int_expression(end, name)?;
        let body = self.branch(body)?;
        let mut out = format!("set {index} = {start}\nset {end_index} = {end}\nloop\n");
        let _ = writeln!(out, "{INDENT}exitwhen {index} > {end_index}");
        push_indented(&mut out, &body);
        let _ = write!(out, "{INDENT}set {index} = {index} + 1\nendloop");
        Ok(out)
    }

    /// `ForLoopAMultiple` or `ForLoopBMultiple`: same `bj_forLoop*Index` /
    /// `bj_forLoop*IndexEnd` loop frame with group-0 child actions in the body.
    fn for_loop_multiple(&mut self, name: &str, eca: EcaRef<'_>) -> Result<String, LowerError> {
        self.definition(name, Kind::Action)?;
        let Some([start, end]) = exact_params(eca.params()) else {
            return Err(malformed(&self.trigger, format!("{name} arity")));
        };
        let letter = Self::loop_letter(name)?;
        let index = format!("bj_forLoop{letter}Index");
        let end_index = format!("bj_forLoop{letter}IndexEnd");
        let start = self.int_expression(start, name)?;
        let end = self.int_expression(end, name)?;
        let body_stmts = self.action_children(name, eca.children())?;
        let mut out = format!("set {index} = {start}\nset {end_index} = {end}\nloop\n");
        let _ = writeln!(out, "{INDENT}exitwhen {index} > {end_index}");
        for stmt in body_stmts {
            push_indented(&mut out, &stmt);
        }
        let _ = write!(out, "{INDENT}set {index} = {index} + 1\nendloop");
        Ok(out)
    }

    /// `ForLoopVar`: the index is the GUI integer variable. The end value stays
    /// in the `exitwhen`, unlike `ForLoopA`, which stores it in `bj_forLoopAIndexEnd`.
    fn for_loop_var(&mut self, params: ParamSlice<'_>) -> Result<String, LowerError> {
        let Some([index_param, start, end, body]) = exact_params(params) else {
            return Err(malformed(&self.trigger, "ForLoopVar arity".into()));
        };
        if index_param.kind() != ParamKind::Variable {
            return Err(unsupported(
                &self.trigger,
                "ForLoopVar index that is not a variable",
            ));
        }
        if self.variable_type(index_param)? != "integer" {
            return Err(unsupported(
                &self.trigger,
                "ForLoopVar index that is not an integer variable",
            ));
        }
        let index = self.expression(index_param, "integer")?;
        let start = self.int_expression(start, "ForLoopVar")?;
        let end = self.int_expression(end, "ForLoopVar")?;
        let body = self.branch(body)?;
        let mut out = format!("set {index} = {start}\nloop\n");
        let _ = writeln!(out, "{INDENT}exitwhen {index} > {end}");
        push_indented(&mut out, &body);
        let _ = write!(out, "{INDENT}set {index} = {index} + 1\nendloop");
        Ok(out)
    }

    /// `ForLoopVarMultiple`: same declared-integer loop frame as `ForLoopVar`,
    /// with group-0 child actions in the body.
    fn for_loop_var_multiple(&mut self, eca: EcaRef<'_>) -> Result<String, LowerError> {
        self.definition("ForLoopVarMultiple", Kind::Action)?;
        let Some([index_param, start, end]) = exact_params(eca.params()) else {
            return Err(malformed(&self.trigger, "ForLoopVarMultiple arity".into()));
        };
        if index_param.kind() != ParamKind::Variable {
            return Err(unsupported(
                &self.trigger,
                "ForLoopVarMultiple index that is not a variable",
            ));
        }
        if self.variable_type(index_param)? != "integer" {
            return Err(unsupported(
                &self.trigger,
                "ForLoopVarMultiple index that is not an integer variable",
            ));
        }
        let index = self.expression(index_param, "integer")?;
        let start = self.int_expression(start, "ForLoopVarMultiple")?;
        let end = self.int_expression(end, "ForLoopVarMultiple")?;
        let body_stmts = self.action_children("ForLoopVarMultiple", eca.children())?;
        let mut out = format!("set {index} = {start}\nloop\n");
        let _ = writeln!(out, "{INDENT}exitwhen {index} > {end}");
        for stmt in body_stmts {
            push_indented(&mut out, &stmt);
        }
        let _ = write!(out, "{INDENT}set {index} = {index} + 1\nendloop");
        Ok(out)
    }

    /// `ForForceMultiple` or `ForGroupMultiple`: lowers group-0 child actions into
    /// a `Trig_<id>_FuncNNNA` callback wrapper and emits a call to the callee
    /// derived from `Catalog` (either the action's own `ScriptName` alias or its
    /// single-action counterpart `ForForce` / `ForGroup`).
    fn for_callback_multiple(&mut self, name: &str, eca: EcaRef<'_>) -> Result<String, LowerError> {
        let def = self.definition(name, Kind::Action)?;
        let Some([target]) = exact_params(eca.params()) else {
            return Err(malformed(&self.trigger, format!("{name} arity")));
        };
        if def.parameter_types.len() != 1 {
            return Err(malformed(&self.trigger, format!("{name} arity")));
        }
        let callee = if let Some(alias) = def.script_name.as_deref() {
            alias
        } else {
            let base = name
                .strip_suffix("Multiple")
                .ok_or_else(|| malformed(&self.trigger, format!("unexpected action {name:?}")))?;
            let base_def = self.definition(base, Kind::Action)?;
            base_def.script_name.as_deref().unwrap_or(&base_def.name)
        };
        let expected = def.parameter_types[0].as_str();
        let target_expr = self.expression(target, expected)?;
        let body_stmts = self.action_children(name, eca.children())?;
        let body = body_stmts.join("\n");
        let callback = self.wrapper('A', "nothing", &body);
        Ok(format!("call {callee}({target_expr}, function {callback})"))
    }

    /// A numeric literal: a decimal, or an object code written bare or quoted.
    fn number_literal(&self, literal: &str) -> Result<String, LowerError> {
        number_text(literal)
            .ok_or_else(|| malformed(&self.trigger, format!("numeric literal {literal:?}")))
    }

    /// The single wrapped action an `IfThenElse` branch holds.
    fn branch(&mut self, param: ParamRef<'_>) -> Result<String, LowerError> {
        match param.sub() {
            Some(sub)
                if param.kind() == ParamKind::Function && sub.kind == SubKind::WrappedAction =>
            {
                let name = self.name(sub.name)?.to_string();
                self.statement(&name, sub.params)
            }
            _ => Err(unsupported(
                &self.trigger,
                "code parameter that is not a single wrapped action",
            )),
        }
    }

    /// Declares a wrapper function and returns its name. Its body is queued
    /// ahead of the trigger's own functions, so every wrapper is defined
    /// before the function that refers to it. `suffix` is `C` for a boolexpr
    /// wrapper and `A` for a code wrapper.
    fn wrapper(&mut self, suffix: char, return_type: &str, body: &str) -> String {
        self.wrapper_count += 1;
        let name = format!("Trig_{}_Func{:03}{suffix}", self.id, self.wrapper_count);
        let _ = writeln!(
            self.wrappers,
            "function {name} takes nothing returns {return_type}"
        );
        for line in body.lines() {
            let _ = writeln!(self.wrappers, "{INDENT}{line}");
        }
        self.wrappers.push_str("endfunction\n\n");
        name
    }
}

#[cfg(test)]
mod tests {
    use super::lower;
    use crate::catalog::Catalog;
    use crate::{Wct, Wtg};

    const DATA: &str = "\
[TriggerTypes]
integer=0,1,1,WESTRING_integer
boolean=0,1,1,WESTRING_boolean
[TriggerTypeDefaults]
integer=0
[TriggerActions]
DoNothing=0,nothing
ForLoopVar=1,integervar,integer,integer,code
";

    fn u(v: &mut Vec<u8>, n: u32) {
        v.extend_from_slice(&n.to_le_bytes());
    }

    fn s(v: &mut Vec<u8>, text: &str) {
        v.extend_from_slice(text.as_bytes());
        v.push(0);
    }

    fn param(kind: u32, value: &str, sub: Option<Vec<u8>>) -> Vec<u8> {
        let mut v = Vec::new();
        u(&mut v, kind);
        s(&mut v, value);
        u(&mut v, sub.is_some() as u32);
        if let Some(sub) = sub {
            v.extend_from_slice(&sub);
        }
        u(&mut v, 0);
        v
    }

    fn action(name: &str, index: &str) -> Vec<u8> {
        let mut body = Vec::new();
        u(&mut body, 2);
        s(&mut body, "DoNothing");
        u(&mut body, 1);
        let call = param(2, "", Some(body));
        let mut eca = Vec::new();
        u(&mut eca, 2);
        s(&mut eca, name);
        u(&mut eca, 1);
        eca.extend(param(1, index, None));
        eca.extend(param(3, "1", None));
        eca.extend(param(3, "10", None));
        eca.extend(call);
        eca
    }

    fn file(var_type: &str, index: &str) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(b"WTG!");
        u(&mut v, 4);
        u(&mut v, 1);
        u(&mut v, 1);
        s(&mut v, "Cat");
        u(&mut v, 1);
        u(&mut v, 1);
        s(&mut v, index);
        s(&mut v, var_type);
        u(&mut v, 1);
        u(&mut v, 0);
        u(&mut v, 0);
        s(&mut v, "");
        u(&mut v, 1);
        s(&mut v, "Loop");
        s(&mut v, "");
        u(&mut v, 1);
        u(&mut v, 0);
        u(&mut v, 0);
        u(&mut v, 0);
        u(&mut v, 1);
        let eca = action("ForLoopVar", index);
        u(&mut v, 1);
        v.extend_from_slice(&eca);
        v
    }

    fn lower_file(bytes: &[u8]) -> Result<String, super::LowerError> {
        let catalog =
            Catalog::parse("synthetic-TriggerData.txt", "synthetic", "test", DATA).unwrap();
        let parsed = Wtg::parse(bytes, &catalog.arity().unwrap()).unwrap();
        let mut wct_bytes = Vec::new();
        u(&mut wct_bytes, 0);
        u(&mut wct_bytes, 1);
        u(&mut wct_bytes, 0);
        let wct = Wct::parse(&wct_bytes).unwrap();
        lower(&parsed, &wct, &catalog)
    }

    #[test]
    fn for_loop_var_indexes_the_declared_integer() {
        let jass = lower_file(&file("integer", "Count")).unwrap();
        assert!(
            jass.contains(
                "function Trig_Loop_Actions takes nothing returns nothing\n    set udg_Count = 1\n    loop\n        exitwhen udg_Count > 10\n        call DoNothing()\n        set udg_Count = udg_Count + 1\n    endloop\nendfunction\n"
            ),
            "{jass}"
        );
        assert!(!jass.contains("bj_forLoop"), "{jass}");
        assert_eq!(
            lower_file(&file("boolean", "Flag")).unwrap_err(),
            super::LowerError::Unsupported {
                context: "Loop".into(),
                construct: "ForLoopVar index that is not an integer variable".into(),
            }
        );
    }
}
