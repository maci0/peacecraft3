//! Headless script chapter execution with explicit, observed outcome gates.
//! Timer delivery is a host contract; this module does not invent game timing.
use crate::scripts::{AssetIdentity, MapScripts, SourceDigest};
use pcx_script::{Host, Value, value::FunctionId};
use std::collections::BTreeMap;

/// A game host advances its state and supplies due callbacks in its evidenced order.
/// There is no default implementation that silently drops native timers.
pub trait CampaignHost: Host {
    fn advance_tick(&mut self, tick: u64) -> Result<Vec<FunctionId>, String>;
}

/// WC3 script format entrypoints for unchanged-map execution. These are
/// format identifiers, not map content: every shipped map script declares
/// `config` and `main`, and the headless harness starts from them rather
/// than an injected victory stimulus.
pub const UNCHANGED_MAP_ENTRYPOINTS: [&str; 2] = ["config", "main"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Gate {
    Dialogue,
    Quest,
    Victory,
    EndGame,
}
#[derive(Debug, Clone)]
pub struct OutcomeCheck {
    pub tick: u64,
    pub gate: Gate,
    /// Declared, zero-argument boolean function querying real script/host state.
    pub predicate: String,
}
#[derive(Debug, Clone)]
pub struct ScriptCall {
    pub tick: u64,
    pub function: String,
    pub args: Vec<Value>,
}
#[derive(Debug, Clone)]
pub struct ChapterPlan {
    pub name: String,
    pub ticks: u64,
    /// Explicit load entrypoints, usually config/main, in declaration order.
    pub entrypoints: Vec<String>,
    pub calls: Vec<ScriptCall>,
    pub outcomes: Vec<OutcomeCheck>,
}

impl ChapterPlan {
    /// Unchanged-map playthrough plan from authored entrypoints and explicit
    /// outcome gates. `config`/`main` are the WC3 script format entrypoints;
    /// any other entrypoint refuses so an injected victory stimulus cannot
    /// stand in for authored objectives. All four gates must be present;
    /// `run_chapter` re-checks them at execution time.
    pub fn unchanged_map(
        name: String,
        ticks: u64,
        calls: Vec<ScriptCall>,
        outcomes: Vec<OutcomeCheck>,
    ) -> Result<Self, String> {
        if name.is_empty() || ticks == 0 {
            return Err("chapter name and nonzero tick count are required".into());
        }
        let plan = Self {
            name,
            ticks,
            entrypoints: UNCHANGED_MAP_ENTRYPOINTS
                .iter()
                .map(|entry| entry.to_string())
                .collect(),
            calls,
            outcomes,
        };
        let mut missing = [Gate::Dialogue, Gate::Quest, Gate::Victory, Gate::EndGame]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        for check in &plan.outcomes {
            if check.tick >= plan.ticks {
                return Err(format!(
                    "outcome {:?} tick {} outside chapter",
                    check.gate, check.tick
                ));
            }
            if check.predicate.is_empty() {
                return Err("outcome predicate must name a declared function".into());
            }
            missing.remove(&check.gate);
        }
        if !missing.is_empty() {
            return Err(format!(
                "chapter is missing explicit outcome gates {missing:?}"
            ));
        }
        Ok(plan)
    }

    /// Whether this plan runs a map unchanged: exactly the WC3 script format
    /// entrypoints, in declaration order. The campaign driver uses this to
    /// refuse injected victory stimuli before execution.
    pub fn is_unchanged_map(&self) -> bool {
        self.entrypoints.len() == UNCHANGED_MAP_ENTRYPOINTS.len()
            && self
                .entrypoints
                .iter()
                .zip(UNCHANGED_MAP_ENTRYPOINTS.iter())
                .all(|(entry, expected)| entry == expected)
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CallRecord {
    pub sequence: u64,
    pub tick: Option<u64>,
    pub phase: String,
    pub function: String,
    pub result: Value,
}
#[derive(Debug, Clone, PartialEq)]
pub struct NativeRecord {
    pub sequence: u64,
    pub tick: Option<u64>,
    pub name: String,
    pub args: Vec<Value>,
    pub result: Value,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ChapterTrace {
    pub chapter: String,
    pub identity: AssetIdentity,
    pub sources: Vec<SourceDigest>,
    pub ticks: u64,
    pub calls: Vec<CallRecord>,
    pub natives: Vec<NativeRecord>,
    pub gates: Vec<(u64, Gate, String)>,
}
impl ChapterTrace {
    /// Canonical script trace. Text is hex UTF-8 and reals are raw f32 bits.
    /// This is separate from the existing unit-state trace: neither loses fields.
    pub fn encode(&self) -> Vec<u8> {
        use std::fmt::Write;
        let mut out = format!(
            "pcx-script-trace {}\nchapter {}\nedition {}\nversion {}\nasset-source {}\nticks {}\n",
            if self
                .calls
                .iter()
                .map(|c| &c.result)
                .chain(
                    self.natives
                        .iter()
                        .flat_map(|n| n.args.iter().chain(std::iter::once(&n.result)))
                )
                .any(|v| matches!(v,Value::Str(s) if s.as_utf8().is_err()))
            {
                2
            } else {
                1
            },
            hex(&self.chapter),
            hex(&self.identity.edition),
            hex(&self.identity.version),
            hex(&self.identity.source),
            self.ticks
        );
        for source in &self.sources {
            let _ = writeln!(out, "source {} {:016x}", hex(&source.label), source.hash);
        }
        let mut events = BTreeMap::new();
        for call in &self.calls {
            events.insert(
                call.sequence,
                format!(
                    "call {} {} {} {}",
                    tick_text(call.tick),
                    hex(&call.phase),
                    hex(&call.function),
                    value_text(&call.result)
                ),
            );
        }
        for native in &self.natives {
            let mut row = format!(
                "native {} {} {}",
                tick_text(native.tick),
                hex(&native.name),
                native.args.len()
            );
            for arg in &native.args {
                let _ = write!(row, " {}", value_text(arg));
            }
            let _ = write!(row, " result {}", value_text(&native.result));
            events.insert(native.sequence, row);
        }
        for (sequence, event) in events {
            let _ = writeln!(out, "event {sequence} {event}");
        }
        for (tick, gate, predicate) in &self.gates {
            let _ = writeln!(out, "gate {tick} {gate:?} {}", hex(predicate));
        }
        out.into_bytes()
    }
}
fn hex(text: impl AsRef<[u8]>) -> String {
    let text = text.as_ref();
    use std::fmt::Write;
    if text.is_empty() {
        return "-".into();
    }
    let mut out = String::new();
    for byte in text {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
fn value_text(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => format!("bool:{b}"),
        Value::Int(i) => format!("int:{i}"),
        Value::Real(r) => format!("real:{:08x}", r.to_bits()),
        Value::Str(s) => format!("string:{}", hex(s)),
        Value::Code(id) => format!("code:{}", id.0),
        Value::Handle(id) => format!("host-handle:{}", id.token()),
    }
}
fn tick_text(tick: Option<u64>) -> String {
    tick.map(|t| t.to_string()).unwrap_or_else(|| "init".into())
}
struct RecordingHost<H> {
    inner: H,
    tick: Option<u64>,
    natives: Vec<NativeRecord>,
    sequence: u64,
}
impl<H> RecordingHost<H> {
    fn record_script_call(
        &mut self,
        name: &str,
        args: &[Value],
        call: Option<pcx_script::ScriptCall>,
    ) -> Option<pcx_script::ScriptCall> {
        if call.is_some() && matches!(name, "SetPlayerState" | "StartCampaignAI" | "StartMeleeAI") {
            let sequence = self.next_sequence();
            self.natives.push(NativeRecord {
                sequence,
                tick: self.tick,
                name: name.into(),
                args: args.to_vec(),
                result: Value::Null,
            });
        }
        call
    }
    fn next_sequence(&mut self) -> u64 {
        let sequence = self.sequence;
        self.sequence += 1;
        sequence
    }
}
impl<H: Host> Host for RecordingHost<H> {
    fn real_ops(&self) -> Option<&dyn pcx_script::RealOps> {
        self.inner.real_ops()
    }

    fn script_entry_error(&self) -> Option<String> {
        self.inner.script_entry_error()
    }
    fn retain_script_failure(&mut self, diagnostic: &str) {
        self.inner.retain_script_failure(diagnostic);
    }

    fn checkpoint(&mut self, name: &str, args: &[Value]) -> Result<bool, String> {
        self.inner.checkpoint(name, args)
    }
    fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
        self.inner.suspend(name, args)
    }
    fn park_thread(&mut self) -> Result<u64, String> {
        self.inner.park_thread()
    }
    fn resume_thread(&mut self, ticket: u64) -> Result<(), String> {
        self.inner.resume_thread(ticket)
    }
    fn leave_thread(&mut self) -> Result<(), String> {
        self.inner.leave_thread()
    }
    fn after_script_spawn(&mut self) -> Result<Option<pcx_script::ScriptCall>, String> {
        self.inner.after_script_spawn()
    }
    fn begin_script_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        let call = self.inner.begin_script_call(name, args)?;
        Ok(self.record_script_call(name, args, call))
    }
    fn begin_initialized_script_call(
        &mut self,
        name: &str,
        args: &[Value],
        owner: pcx_script::eval::InitializedVmCall<'_>,
    ) -> Result<Option<pcx_script::ScriptCall>, String> {
        let call = self
            .inner
            .begin_initialized_script_call(name, args, owner)?;
        Ok(self.record_script_call(name, args, call))
    }
    fn continue_script_call(&mut self, value: Value) -> Result<pcx_script::ScriptCall, String> {
        self.inner.continue_script_call(value)
    }
    fn abort_script_calls(&mut self) {
        self.inner.abort_script_calls();
    }
    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let result = self.inner.native(name, args)?;
        let sequence = self.next_sequence();
        self.natives.push(NativeRecord {
            sequence,
            tick: self.tick,
            name: name.into(),
            args: args.to_vec(),
            result: result.clone(),
        });
        Ok(result)
    }
    fn native_with_strings(
        &mut self,
        name: &str,
        args: &[Value],
        strings: &pcx_script::text::NativeStringLookup<'_>,
    ) -> Result<Value, String> {
        let result = self.inner.native_with_strings(name, args, strings)?;
        let sequence = self.next_sequence();
        self.natives.push(NativeRecord {
            sequence,
            tick: self.tick,
            name: name.into(),
            args: args.to_vec(),
            result: result.clone(),
        });
        Ok(result)
    }
    fn string_hash(&self, bytes: &[u8]) -> Result<i32, String> {
        self.inner.string_hash(bytes)
    }
    fn string_case(&self, bytes: &[u8], upper: bool) -> Result<pcx_script::ScriptString, String> {
        self.inner.string_case(bytes, upper)
    }
    fn substring(
        &self,
        bytes: &[u8],
        start: i32,
        end: i32,
    ) -> Result<Option<pcx_script::ScriptString>, String> {
        self.inner.substring(bytes, start, end)
    }
    fn native_table_string(&self, id: u32) -> Result<Option<String>, String> {
        self.inner.native_table_string(id)
    }
    fn resolve_table_string(&self, id: u32) -> Result<Option<String>, String> {
        self.inner.resolve_table_string(id)
    }
    fn code_tag(&self, tag: &str) -> Option<String> {
        self.inner.code_tag(tag)
    }
}

/// Run all authored entrypoints, tick callbacks and scenario calls, then evaluate
/// outcome predicates at their scheduled ticks. False/non-boolean is failure.
/// This harness orders host callbacks before player/script calls, then predicates;
/// that ordering is not a claim about the original engine's unmeasured event loop.
pub fn run_chapter<H: CampaignHost>(
    scripts: &MapScripts,
    plan: &ChapterPlan,
    host: H,
) -> Result<ChapterTrace, String> {
    if plan.name.is_empty() || plan.entrypoints.is_empty() || plan.ticks == 0 {
        return Err("chapter name, entrypoints and nonzero tick count are required".into());
    }
    let mut required = [Gate::Dialogue, Gate::Quest, Gate::Victory, Gate::EndGame]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let mut checks = BTreeMap::<u64, Vec<&OutcomeCheck>>::new();
    for check in &plan.outcomes {
        if check.tick >= plan.ticks {
            return Err(format!(
                "outcome {:?} tick {} outside chapter",
                check.gate, check.tick
            ));
        }
        let function = scripts
            .program()
            .function(&check.predicate)
            .ok_or_else(|| format!("outcome predicate {:?} is not declared", check.predicate))?;
        if !function.params.is_empty() || function.ret.kind != pcx_script::TypeKind::Boolean {
            return Err(format!(
                "outcome predicate {:?} must take nothing and return boolean",
                check.predicate
            ));
        }
        required.remove(&check.gate);
        checks.entry(check.tick).or_default().push(check);
    }
    if !required.is_empty() {
        return Err(format!(
            "chapter is missing explicit outcome gates {required:?}"
        ));
    }
    let mut calls = BTreeMap::<u64, Vec<&ScriptCall>>::new();
    for call in &plan.calls {
        if call.tick >= plan.ticks {
            return Err(format!(
                "call {:?} tick {} outside chapter",
                call.function, call.tick
            ));
        }
        calls.entry(call.tick).or_default().push(call);
    }
    // Validate all entrypoints before globals or other native effects run.
    for name in &plan.entrypoints {
        let function = scripts
            .program()
            .function(name)
            .ok_or_else(|| format!("entrypoint {name:?} is not declared"))?;
        if !function.params.is_empty() || function.ret.kind != pcx_script::TypeKind::Nothing {
            return Err(format!(
                "entrypoint {name:?} must take nothing and return nothing"
            ));
        }
    }
    let mut trace = ChapterTrace {
        chapter: plan.name.clone(),
        identity: scripts.identity.clone(),
        sources: scripts.digests.clone(),
        ticks: plan.ticks,
        calls: Vec::new(),
        natives: Vec::new(),
        gates: Vec::new(),
    };
    let mut vm = scripts.vm(RecordingHost {
        inner: host,
        tick: None,
        natives: Vec::new(),
        sequence: 0,
    });
    for name in &plan.entrypoints {
        let result = vm
            .call(name, &[])
            .map_err(|e| scripts.diagnostic(&vm, &e))?;
        trace.calls.push(CallRecord {
            sequence: vm.host().inner.next_sequence(),
            tick: None,
            phase: "entry".into(),
            function: name.clone(),
            result,
        });
    }
    for tick in 0..plan.ticks {
        vm.host().inner.tick = Some(tick);
        let callbacks = vm
            .host()
            .inner
            .inner
            .advance_tick(tick)
            .map_err(|e| format!("chapter {:?} tick {tick}: {e}", plan.name))?;
        for id in callbacks {
            let function = scripts
                .program()
                .functions()
                .get(id.index())
                .ok_or_else(|| {
                    format!("tick {tick}: callback function id {} is not declared", id.0)
                })?;
            let name = function.name.clone();
            let result = vm
                .call(&name, &[])
                .map_err(|e| format!("tick {tick}: {}", scripts.diagnostic(&vm, &e)))?;
            trace.calls.push(CallRecord {
                sequence: vm.host().inner.next_sequence(),
                tick: Some(tick),
                phase: "callback".into(),
                function: name,
                result,
            });
        }
        for call in calls.get(&tick).into_iter().flatten() {
            let result = vm
                .call(&call.function, &call.args)
                .map_err(|e| format!("tick {tick}: {}", scripts.diagnostic(&vm, &e)))?;
            trace.calls.push(CallRecord {
                sequence: vm.host().inner.next_sequence(),
                tick: Some(tick),
                phase: "script".into(),
                function: call.function.clone(),
                result,
            });
        }
        for check in checks.get(&tick).into_iter().flatten() {
            let result = vm.call(&check.predicate, &[]).map_err(|e| {
                format!(
                    "tick {tick} {:?}: {}",
                    check.gate,
                    scripts.diagnostic(&vm, &e)
                )
            })?;
            if result != Value::Bool(true) {
                return Err(format!(
                    "chapter {:?} tick {tick} {:?} predicate {:?} returned {result}; expected true",
                    plan.name, check.gate, check.predicate
                ));
            }
            trace.calls.push(CallRecord {
                sequence: vm.host().inner.next_sequence(),
                tick: Some(tick),
                phase: format!("check:{:?}", check.gate),
                function: check.predicate.clone(),
                result,
            });
            trace
                .gates
                .push((tick, check.gate, check.predicate.clone()));
        }
    }
    trace.natives = std::mem::take(&mut vm.host().inner.natives);
    Ok(trace)
}

/// Each chapter gets a fresh host/VM. A failed chapter prevents the next from running.
/// Chapter order and sources come from the caller's parsed campaign manifest.
pub fn run_campaign<H: CampaignHost>(
    chapters: &[(&MapScripts, &ChapterPlan)],
    mut host: impl FnMut(usize, &MapScripts) -> Result<H, String>,
) -> Result<Vec<ChapterTrace>, String> {
    if chapters.is_empty() {
        return Err("campaign has no chapters".into());
    }
    let mut results = Vec::new();
    for (index, (scripts, plan)) in chapters.iter().enumerate() {
        let runtime = host(index, scripts)?;
        results.push(
            run_chapter(scripts, plan, runtime)
                .map_err(|e| format!("campaign chapter {index} {:?}: {e}", plan.name))?,
        );
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripts::ScriptAsset;
    const MAP: &[u8] = b"globals\ninteger stage = 0\nendglobals\nfunction config takes nothing returns nothing\nendfunction\nfunction main takes nothing returns nothing\nset stage = 1\nendfunction\nfunction Dialogue takes nothing returns boolean\nreturn stage >= 1\nendfunction\nfunction Quest takes nothing returns boolean\nreturn stage >= 2\nendfunction\nfunction Victory takes nothing returns boolean\nreturn stage >= 3\nendfunction\nfunction EndGame takes nothing returns boolean\nreturn stage >= 4\nendfunction\nfunction Callback takes nothing returns nothing\nset stage = stage + 1\nendfunction\nfunction Complete takes nothing returns nothing\nset stage = stage + 1\nendfunction\n";
    fn scripts() -> MapScripts {
        MapScripts::compile(
            AssetIdentity {
                edition: "synthetic".into(),
                version: "fixture-1".into(),
                source: "memory".into(),
            },
            ScriptAsset {
                label: "common.j",
                bytes: b"native FixtureUnsupported takes nothing returns nothing\n",
            },
            ScriptAsset {
                label: "Blizzard.j",
                bytes: b"function FixtureBJ takes nothing returns nothing\nendfunction\n",
            },
            ScriptAsset {
                label: "war3map.j",
                bytes: MAP,
            },
            None,
        )
        .unwrap()
    }
    struct Runtime {
        callback: FunctionId,
        deliver: bool,
    }
    impl Host for Runtime {
        fn native(&mut self, name: &str, _: &[Value]) -> Result<Value, String> {
            Err(format!("unsupported {name}"))
        }
    }
    impl CampaignHost for Runtime {
        fn advance_tick(&mut self, tick: u64) -> Result<Vec<FunctionId>, String> {
            Ok(if self.deliver && tick == 1 {
                vec![self.callback]
            } else {
                Vec::new()
            })
        }
    }
    fn plan() -> ChapterPlan {
        ChapterPlan {
            name: "synthetic-chapter".into(),
            ticks: 4,
            entrypoints: vec!["config".into(), "main".into()],
            calls: vec![
                ScriptCall {
                    tick: 2,
                    function: "Complete".into(),
                    args: Vec::new(),
                },
                ScriptCall {
                    tick: 3,
                    function: "Complete".into(),
                    args: Vec::new(),
                },
            ],
            outcomes: [
                (0, Gate::Dialogue, "Dialogue"),
                (1, Gate::Quest, "Quest"),
                (2, Gate::Victory, "Victory"),
                (3, Gate::EndGame, "EndGame"),
            ]
            .into_iter()
            .map(|(tick, gate, predicate)| OutcomeCheck {
                tick,
                gate,
                predicate: predicate.into(),
            })
            .collect(),
        }
    }
    fn gates() -> Vec<OutcomeCheck> {
        [
            (0, Gate::Dialogue, "Dialogue"),
            (1, Gate::Quest, "Quest"),
            (2, Gate::Victory, "Victory"),
            (3, Gate::EndGame, "EndGame"),
        ]
        .into_iter()
        .map(|(tick, gate, predicate)| OutcomeCheck {
            tick,
            gate,
            predicate: predicate.into(),
        })
        .collect()
    }
    #[test]
    fn unchanged_map_constructor_pins_format_entrypoints_and_all_gates() {
        let plan =
            ChapterPlan::unchanged_map("synthetic-chapter".into(), 4, Vec::new(), gates()).unwrap();
        assert!(plan.is_unchanged_map());
        assert_eq!(
            plan.entrypoints,
            vec!["config".to_string(), "main".to_string()]
        );
        assert!(ChapterPlan::unchanged_map(String::new(), 4, Vec::new(), gates()).is_err());
        assert!(
            ChapterPlan::unchanged_map("synthetic-chapter".into(), 0, Vec::new(), gates()).is_err()
        );
        let mut partial = gates();
        partial.pop();
        assert!(
            ChapterPlan::unchanged_map("synthetic-chapter".into(), 4, Vec::new(), partial)
                .unwrap_err()
                .contains("EndGame")
        );
        let mut swapped = plan.clone();
        swapped.entrypoints = vec!["main".into(), "config".into()];
        assert!(!swapped.is_unchanged_map());
    }
    #[test]
    fn every_gate_is_observed_and_a_missing_callback_cannot_pass() {
        let scripts = scripts();
        let plan = plan();
        let callback = scripts.program().function_id("Callback").unwrap();
        let first = run_chapter(
            &scripts,
            &plan,
            Runtime {
                callback,
                deliver: true,
            },
        )
        .unwrap();
        assert_eq!(first.gates.len(), 4);
        for _ in 0..100 {
            assert_eq!(
                run_chapter(
                    &scripts,
                    &plan,
                    Runtime {
                        callback,
                        deliver: true
                    }
                )
                .unwrap()
                .encode(),
                first.encode()
            );
        }
        let failure = run_chapter(
            &scripts,
            &plan,
            Runtime {
                callback,
                deliver: false,
            },
        )
        .unwrap_err();
        assert!(failure.contains("tick 1 Quest"), "{failure}");
        assert!(failure.contains("false"));
        let mut missing = plan.clone();
        missing.outcomes.pop();
        assert!(
            run_chapter(
                &scripts,
                &missing,
                Runtime {
                    callback,
                    deliver: true
                }
            )
            .unwrap_err()
            .contains("EndGame")
        );
    }
    #[test]
    fn campaign_stops_before_opening_next_chapter_after_failed_real_predicate() {
        let scripts = scripts();
        let plan = plan();
        let mut opened = Vec::new();
        let result = run_campaign(&[(&scripts, &plan), (&scripts, &plan)], |index, scripts| {
            opened.push(index);
            Ok(Runtime {
                callback: scripts.program().function_id("Callback").unwrap(),
                deliver: false,
            })
        });
        assert!(result.unwrap_err().contains("chapter 0"));
        assert_eq!(opened, [0]);
    }
    #[test]
    fn missing_entrypoint_and_out_of_bounds_call_fail_before_execution() {
        let scripts = scripts();
        let mut plan = plan();
        let callback = scripts.program().function_id("Callback").unwrap();
        plan.entrypoints.push("NotDeclared".into());
        assert!(
            run_chapter(
                &scripts,
                &plan,
                Runtime {
                    callback,
                    deliver: true
                }
            )
            .unwrap_err()
            .contains("NotDeclared")
        );
        plan.entrypoints.pop();
        plan.calls[0].tick = 4;
        assert!(
            run_chapter(
                &scripts,
                &plan,
                Runtime {
                    callback,
                    deliver: true
                }
            )
            .unwrap_err()
            .contains("outside chapter")
        );
    }
}

#[cfg(test)]
mod recording_tests {
    use super::*;
    use crate::scripts::ScriptAsset;
    #[test]
    fn native_observations_keep_order_relative_to_entrypoints_and_gate_calls() {
        let common = b"native Probe takes nothing returns boolean\n";
        let blizzard =
            b"function Observed takes nothing returns boolean\nreturn Probe()\nendfunction\n";
        let map = b"function config takes nothing returns nothing\nendfunction\nfunction main takes nothing returns nothing\ncall Probe()\nendfunction\n";
        let scripts = MapScripts::compile(
            AssetIdentity {
                edition: "synthetic".into(),
                version: "1".into(),
                source: "memory".into(),
            },
            ScriptAsset {
                label: "common.j",
                bytes: common,
            },
            ScriptAsset {
                label: "Blizzard.j",
                bytes: blizzard,
            },
            ScriptAsset {
                label: "war3map.j",
                bytes: map,
            },
            None,
        )
        .unwrap();
        struct Observed(bool);
        impl Host for Observed {
            fn native(&mut self, name: &str, _: &[Value]) -> Result<Value, String> {
                if name == "Probe" {
                    Ok(Value::Bool(self.0))
                } else {
                    Err(name.into())
                }
            }
        }
        impl CampaignHost for Observed {
            fn advance_tick(&mut self, _: u64) -> Result<Vec<FunctionId>, String> {
                Ok(Vec::new())
            }
        }
        let plan = ChapterPlan {
            name: "host-observed".into(),
            ticks: 1,
            entrypoints: vec!["config".into(), "main".into()],
            calls: Vec::new(),
            outcomes: [Gate::Dialogue, Gate::Quest, Gate::Victory, Gate::EndGame]
                .into_iter()
                .map(|gate| OutcomeCheck {
                    tick: 0,
                    gate,
                    predicate: "Observed".into(),
                })
                .collect(),
        };
        assert!(
            run_chapter(&scripts, &plan, Observed(false))
                .unwrap_err()
                .contains("false")
        );
        let trace = run_chapter(&scripts, &plan, Observed(true)).unwrap();
        assert_eq!(trace.natives.len(), 5);
        assert!(trace.natives[0].sequence < trace.calls[1].sequence);
        let text = String::from_utf8(trace.encode()).unwrap();
        let events: Vec<_> = text
            .lines()
            .filter(|line| line.starts_with("event "))
            .collect();
        assert!(events[1].contains(" native "));
        assert!(events[2].contains(" call "));
        for (i, event) in events.iter().enumerate() {
            assert!(event.starts_with(&format!("event {i} ")));
        }
    }
}

#[cfg(test)]
mod native_string_recording_tests {
    use super::*;
    use pcx_script::Host;
    #[test]
    fn string_rules_recording_preserves_raw_builtin_results_without_native_events() {
        let world = crate::neutral_player::native_case_world_fixture(
            Some(b"STRING 7\r\n{\r\njmx\r\n}\r\n"),
            crate::playercolor_host::ScriptStringPolicy::synthetic_fixture(),
        );
        let program = world.context().scripts.shared_program();
        let recording = RecordingHost {
            inner: world,
            tick: Some(9),
            natives: Vec::new(),
            sequence: 0,
        };
        let mut vm = pcx_script::Vm::new(&program, recording);
        assert_eq!(
            vm.call("change", &[Value::Str("jm".into())]).unwrap(),
            Value::Str("eh".into())
        );
        assert_eq!(
            vm.call("cut", &[Value::Str(vec![0xff, 0xc3].into())])
                .unwrap(),
            Value::Str(vec![0xff].into())
        );
        assert!(vm.host().natives.is_empty());
        assert_eq!(vm.host().sequence, 0);
    }
    #[test]
    fn string_hash_recording_forwards_policy_without_duplicate_native_events() {
        let policy = crate::playercolor_host::ScriptHashPolicy::synthetic_fixture();
        let expected = policy.hash(b"TRIGSTR_7").unwrap();
        let world = crate::neutral_player::native_hash_world_fixture(None, Some(policy));
        let program = world.context().scripts.shared_program();
        let recording = RecordingHost {
            inner: world,
            tick: Some(9),
            natives: Vec::new(),
            sequence: 0,
        };
        let mut vm = pcx_script::Vm::new(&program, recording);
        assert_eq!(
            vm.call("hash", &[Value::Str("TRIGSTR_7".into())]).unwrap(),
            Value::Int(expected)
        );
        assert!(vm.host().natives.is_empty());
        assert_eq!(vm.host().sequence, 0);
    }
    #[test]
    fn native_string_recording_forwards_once_and_records_original_argument() {
        let world = crate::neutral_player::native_string_world_fixture(Some(
            b"STRING 7\r\n{\r\nsource text\r\n}\r\n",
        ));
        let mut recording = RecordingHost {
            inner: world,
            tick: Some(9),
            natives: Vec::new(),
            sequence: 0,
        };
        let arg = Value::Str("TRIGSTR_7".into());
        let source = |_| Ok(Some("TRIGSTR_23 ^^x^^".into()));
        recording
            .native_with_strings("SetMapName", std::slice::from_ref(&arg), &source)
            .unwrap();
        assert_eq!(recording.natives.len(), 1);
        assert_eq!(recording.natives[0].args, [arg]);
        assert_eq!(recording.natives[0].tick, Some(9));
        assert_eq!(
            recording.native_table_string(7).unwrap().as_deref(),
            Some("source text")
        );
        let world = recording.inner;
        assert_eq!(
            world
                .inner()
                .inner()
                .inner()
                .inner()
                .inner()
                .inner()
                .map_config()
                .unwrap()
                .name
                .as_ref()
                .map(|s| s.as_utf8().unwrap()),
            Some("TRIGSTR_23 ^^x^^")
        );
    }
    #[test]
    fn recording_host_forwards_initialized_owner_and_records_callback_once() {
        struct Owner;
        impl Host for Owner {
            fn native(&mut self, name: &str, _: &[Value]) -> Result<Value, String> {
                Err(name.into())
            }
            fn begin_script_call(
                &mut self,
                _: &str,
                _: &[Value],
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                Err("initialized owner was dropped".into())
            }
            fn begin_initialized_script_call(
                &mut self,
                _: &str,
                _: &[Value],
                _: pcx_script::eval::InitializedVmCall<'_>,
            ) -> Result<Option<pcx_script::ScriptCall>, String> {
                Ok(Some(pcx_script::ScriptCall::Return(Value::Null)))
            }
        }
        let syntax = pcx_script::parse_script("native SetPlayerState takes nothing returns nothing\nnative StartCampaignAI takes nothing returns nothing\nfunction main takes nothing returns nothing\ncall SetPlayerState()\ncall StartCampaignAI()\nendfunction\n").unwrap();
        let program = pcx_script::resolve(&syntax).unwrap();
        let host = RecordingHost {
            inner: Owner,
            tick: None,
            natives: Vec::new(),
            sequence: 0,
        };
        let mut vm = pcx_script::Vm::new(&program, host);
        vm.call("main", &[]).unwrap();
        let host = vm.host();
        assert_eq!(host.natives.len(), 2);
        assert_eq!(host.natives[0].name, "SetPlayerState");
        assert_eq!(host.natives[0].sequence, 0);
        assert_eq!(host.natives[1].name, "StartCampaignAI");
        assert_eq!(host.natives[1].sequence, 1);
        assert_eq!(host.sequence, 2);
    }
}
