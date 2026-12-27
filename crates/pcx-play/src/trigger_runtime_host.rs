//! Non-yielding timer-trigger delivery on the existing object arena and clock.
use super::{Entry, Error, Failure, NativeCallback, ObjectHost, timers};
use pcx_script::{HandleId, Value, ast::Expr, value::FunctionId};

/// Caller-qualified defaults; no captured engine value is a production fallback.
#[derive(Clone, Debug)]
pub struct TriggerRuntimeInput {
    pub initial_enabled: bool,
    /// Constant `gameevent` global from the selected ConvertGameEvent source.
    pub timer_event_global: String,
    pub max_timed_events: usize,
    /// Parked `TriggerSleepAction` threads; admitted only when that native is declared.
    pub max_parked_threads: usize,
}

pub(super) struct State {
    pub(super) initial_enabled: bool,
    event: HandleId,
    limit: usize,
    retained: usize,
    pub(super) active: Option<HandleId>,
    pub(super) event_context: Option<HandleId>,
}

pub(super) struct DirectCall {
    previous: Option<HandleId>,
    evaluation: ConditionEvaluation,
}

/// Pending registration selected before a predicate runs, not a function snapshot.
#[derive(Clone, Copy)]
pub(crate) struct ConditionEvaluation {
    trigger: HandleId,
    next: Option<usize>,
    pub(crate) accepted: bool,
}

impl ConditionEvaluation {
    pub(crate) fn trigger(&self) -> HandleId {
        self.trigger
    }

    /// Pass true initially and each completed predicate's value thereafter.
    pub(crate) fn advance(
        &mut self,
        host: &ObjectHost,
        value: bool,
    ) -> Result<Option<FunctionId>, Error> {
        self.accepted &= value;
        let Some(index) = self.next else {
            return Ok(None);
        };
        if matches!(
            host.inner.arena.get(index),
            Some(Entry::DeadTriggerCondition)
        ) {
            self.accepted = false;
            self.next = None;
            return Ok(None);
        }
        let function = host.trigger_condition_function(index, "trigger condition evaluation")?;
        self.next = host.next_trigger_condition(self.trigger, index + 1);
        Ok(Some(function))
    }
}

/// Preparation-time callbacks for inspection or manual delivery.
/// Published timer, synchronous, queued and range delivery reselect live callbacks.
#[derive(Debug)]
pub struct TriggerDelivery {
    pub trigger: HandleId,
    pub conditions: Vec<FunctionId>,
    pub actions: Vec<FunctionId>,
}

impl ObjectHost {
    pub fn with_trigger_runtime(mut self, input: TriggerRuntimeInput) -> Result<Self, Error> {
        let name = "TriggerRegisterTimerEvent";
        let fail = |why| self.inner.error(name, why);
        if self.trigger_runtime.is_some() || self.timers.is_none() || self.triggers.is_none() {
            return Err(fail(Failure::TriggerState(
                "requires trigger admission and timer runtime, once",
            )));
        }
        if self
            .inner
            .arena
            .iter()
            .any(|entry| matches!(entry, Entry::Trigger { .. } | Entry::DeadTrigger))
        {
            return Err(fail(Failure::TriggerState(
                "admit runtime before creating triggers",
            )));
        }
        std::alloc::Layout::array::<HandleId>(input.max_timed_events)
            .map_err(|_| fail(Failure::Capacity))?;
        let source = &self
            .inner
            .program
            .natives()
            .get("CreateTrigger")
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        for (native, args, result, constant) in [
            (name, &["trigger", "real", "boolean"][..], "event", false),
            ("DestroyTrigger", &["trigger"][..], "nothing", false),
            ("GetTriggeringTrigger", &[][..], "trigger", true),
            ("GetTriggerEventId", &[][..], "eventid", true),
            ("ConvertGameEvent", &["integer"][..], "gameevent", true),
        ] {
            Self::contract_in(&self.inner, native, args, result, constant, None, false)?;
            if &self
                .inner
                .program
                .natives()
                .get(native)
                .expect("checked contract")
                .source
                != source
            {
                return Err(fail(Failure::Source));
            }
        }
        for native in ["TimerStart", "TriggerRegisterTimerExpireEvent"] {
            if self
                .inner
                .program
                .natives()
                .get(native)
                .is_some_and(|n| &n.source != source)
            {
                return Err(fail(Failure::Source));
            }
        }
        for (native, params, result) in [
            ("TriggerEvaluate", &["trigger"][..], "boolean"),
            ("TriggerExecute", &["trigger"][..], "nothing"),
            ("ExecuteFunc", &["string"][..], "nothing"),
        ] {
            if self.inner.program.natives().get(native).is_some() {
                Self::contract_in(&self.inner, native, params, result, false, None, false)?;
                if self
                    .inner
                    .program
                    .natives()
                    .get(native)
                    .expect("checked contract")
                    .source
                    != *source
                {
                    return Err(fail(Failure::Source));
                }
            }
        }
        let ty = self
            .inner
            .program
            .types()
            .find(|ty| ty.name == "gameevent")
            .ok_or_else(|| fail(Failure::Signature))?;
        if &ty.source != source || ty.parent != "eventid" {
            return Err(fail(Failure::Source));
        }
        let global = self
            .inner
            .program
            .globals()
            .iter()
            .find(|g| g.name == input.timer_event_global)
            .ok_or_else(|| fail(Failure::Initializer(input.timer_event_global.clone())))?;
        if !global.is_constant
            || global.array
            || global.ty.array
            || global.ty.kind.name() != "gameevent"
            || &global.source != source
        {
            return Err(fail(Failure::Initializer(input.timer_event_global)));
        }
        let Some(Expr::Call { callee, args, .. }) = &global.init else {
            return Err(fail(Failure::Initializer(input.timer_event_global)));
        };
        if !matches!(callee.as_ref(), Expr::Ident(name, _) if name.as_str() == "ConvertGameEvent")
            || args.len() != 1
        {
            return Err(fail(Failure::Initializer(input.timer_event_global)));
        }
        // Same bounded expression evaluator used by the selected enum admission.
        let mut work = 4096;
        let value = super::super::integer(&args[0], 64, &mut work).map_err(fail)?;
        let Value::Handle(event) = self
            .inner
            .convert_for("ConvertGameEvent", &[Value::Int(value)])?
        else {
            unreachable!("enum conversion returns a handle")
        };
        self.trigger_runtime = Some(State {
            initial_enabled: input.initial_enabled,
            event,
            limit: input.max_timed_events,
            retained: 0,
            active: None,
            event_context: None,
        });
        Ok(self)
    }

    pub(super) fn trigger_runtime_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let state = self.trigger_runtime.as_ref()?;
        match name {
            "TriggerRegisterTimerEvent" => Some(self.register_timed_event(args)),
            "DestroyTrigger" => Some((|| {
                let [Value::Handle(trigger)] = args else {
                    return Err(self
                        .inner
                        .error(name, Failure::TriggerState("expected one trigger")));
                };
                self.trigger_enabled(*trigger)
                    .map_err(|e| self.inner.error(name, e.failure))?;
                *self.inner.entry_mut(*trigger)? = Entry::DeadTrigger;
                self.retire_trigger_callbacks(*trigger);
                Ok(Value::Null)
            })()),
            "GetTriggeringTrigger" | "GetTriggerEventId" => Some(if args.is_empty() {
                Ok(match state.active {
                    None => Value::Null,
                    Some(trigger) if name == "GetTriggeringTrigger" => Value::Handle(trigger),
                    Some(_) => state.event_context.map_or(Value::Null, Value::Handle),
                })
            } else {
                Err(self
                    .inner
                    .error(name, Failure::TriggerState("expected no arguments")))
            }),
            _ => None,
        }
    }

    fn register_timed_event(&mut self, args: &[Value]) -> Result<Value, Error> {
        let name = "TriggerRegisterTimerEvent";
        let fail = |why| self.inner.error(name, why);
        let [Value::Handle(trigger), timeout, Value::Bool(periodic)] = args else {
            return Err(fail(Failure::TimerArguments));
        };
        self.trigger_enabled(*trigger)
            .map_err(|e| self.inner.error(name, e.failure))?;
        let timeout = match timeout {
            Value::Real(n) => f64::from(*n),
            Value::Int(n) => f64::from(*n as f32),
            _ => return Err(fail(Failure::TimerArguments)),
        };
        let state = self.trigger_runtime.as_ref().expect("admitted");
        if state.retained >= state.limit {
            return Err(fail(Failure::Budget("timed trigger registration")));
        }
        let run = self.new_timer_run(timeout, *periodic, None, name)?;
        let id = self.inner.allocate(
            Entry::RegisteredTimedEvent {
                trigger: *trigger,
                run,
            },
            name,
        )?;
        self.commit_timer_sequence(&run);
        self.trigger_runtime.as_mut().expect("admitted").retained += 1;
        Ok(Value::Handle(id))
    }

    pub(super) fn prepare_timer_triggers(
        &self,
        source: HandleId,
        timed: bool,
    ) -> Result<Vec<TriggerDelivery>, Error> {
        let name = "timer delivery";
        let mut owners = Vec::new();
        if !timed {
            for entry in &self.inner.arena {
                if let Entry::RegisteredTimerEvent { trigger, timer } = entry
                    && *timer == source
                {
                    owners
                        .try_reserve(1)
                        .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                    owners.push(*trigger);
                }
            }
        }
        if timed && let Entry::RegisteredTimedEvent { trigger, .. } = self.inner.entry(source)? {
            owners
                .try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            owners.push(*trigger);
        }
        if !owners.is_empty() && self.trigger_runtime.is_none() {
            return Err(self.inner.error(
                name,
                Failure::TimerState("expiry-trigger execution is unsupported"),
            ));
        }
        let mut deliveries = Vec::new();
        for trigger in owners {
            if matches!(self.inner.entry(trigger)?, Entry::DeadTrigger)
                || self.trigger_enabled(trigger)? == Some(false)
            {
                continue;
            }
            deliveries
                .try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            deliveries.push(self.trigger_delivery(trigger, name)?);
        }
        Ok(deliveries)
    }

    pub(super) fn trigger_delivery(
        &self,
        trigger: HandleId,
        name: &str,
    ) -> Result<TriggerDelivery, Error> {
        let mut conditions = Vec::new();
        let mut actions = Vec::new();
        for entry in &self.inner.arena {
            let (list, function) = match entry {
                Entry::TriggerCondition(r) if r.trigger == trigger => {
                    let function = match self.inner.entry(r.condition)? {
                        Entry::Condition { .. } => self.condition_callback(r.condition)?.function,
                        Entry::Filter { .. } => self.filter_callback(r.condition)?.function,
                        _ => return Err(self.inner.error(name, Failure::WrongFamily)),
                    };
                    (&mut conditions, function)
                }
                Entry::TriggerAction {
                    trigger: owner,
                    function,
                } if *owner == trigger => (&mut actions, *function),
                _ => continue,
            };
            list.try_reserve(1)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
            list.push(function);
        }
        Ok(TriggerDelivery {
            trigger,
            conditions,
            actions,
        })
    }

    pub fn begin_timer_trigger(
        &mut self,
        expiry: &timers::TimerExpiry,
        index: usize,
    ) -> Result<bool, Error> {
        self.check_timer_expiry(expiry)?;
        let record = expiry
            .triggers()
            .get(index)
            .ok_or_else(|| self.inner.error("timer delivery", Failure::Identity))?;
        if matches!(self.inner.entry(record.trigger)?, Entry::DeadTrigger)
            || self.trigger_enabled(record.trigger)? == Some(false)
        {
            return Ok(false);
        }
        let state = self
            .trigger_runtime
            .as_mut()
            .expect("preflight requires runtime");
        if state.active.is_some() {
            return Err(self.inner.error(
                "timer delivery",
                Failure::TriggerState("unfinished trigger"),
            ));
        }
        state.active = Some(record.trigger);
        state.event_context = Some(state.event);
        let trigger = record.trigger;
        self.record_trigger_eval(trigger);
        Ok(true)
    }

    pub fn finish_timer_trigger(&mut self) {
        if let Some(state) = &mut self.trigger_runtime {
            state.active = None;
            state.event_context = None;
        }
    }

    pub(super) fn begin_trigger_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<pcx_script::ScriptCall>, Error> {
        if name == "ExecuteFunc" && self.trigger_runtime.is_some() {
            if self.inner.program.natives().get(name).is_none() {
                return Ok(None);
            }
            let [arg] = args else {
                return Err(self
                    .inner
                    .error(name, Failure::TriggerState("expected one function name")));
            };
            // Matches `Warcraft III.exe` 1.29.2.9231 `0x490140`: raw C-string lookup
            // via `0x469010` without trigger-table expansion; null, empty, or unknown
            // function names are a no-op; loaded functions run on a new thread.
            let bytes = match arg {
                Value::Null => return Ok(Some(pcx_script::ScriptCall::Return(Value::Null))),
                Value::Str(text) => pcx_script::text::native_c_bytes(text.as_bytes()),
                _ => {
                    return Err(self
                        .inner
                        .error(name, Failure::TriggerState("expected one function name")));
                }
            };
            if bytes.is_empty() {
                return Ok(Some(pcx_script::ScriptCall::Return(Value::Null)));
            }
            let Ok(callee) = std::str::from_utf8(bytes) else {
                return Ok(Some(pcx_script::ScriptCall::Return(Value::Null)));
            };
            let Some(id) = self.inner.program.function_id(callee) else {
                return Ok(Some(pcx_script::ScriptCall::Return(Value::Null)));
            };
            let function = &self.inner.program.functions()[id.index()];
            if !function.params.is_empty() {
                return Err(self.inner.error(
                    name,
                    Failure::TriggerState("ExecuteFunc target must take nothing"),
                ));
            }
            self.enter_spawned_thread();
            return Ok(Some(pcx_script::ScriptCall::Spawn(vec![id])));
        }
        if !matches!(name, "TriggerEvaluate" | "TriggerExecute") || self.trigger_runtime.is_none() {
            return Ok(None);
        }
        if self.inner.program.natives().get(name).is_none() {
            return Err(self.inner.error(name, Failure::Signature));
        }
        let [Value::Handle(trigger)] = args else {
            return Err(self
                .inner
                .error(name, Failure::TriggerState("expected one trigger")));
        };
        // Explicit calls validate identity but do not depend on automatic-event enablement.
        self.trigger_enabled(*trigger)?;
        if name == "TriggerExecute" {
            // Native `CTrigger::Execute` (`0x4fb240`/`0x4fb248`) increments both counters
            // before running the action list.
            self.record_trigger_eval(*trigger);
            self.record_trigger_exec(*trigger);
            let callbacks = self.trigger_actions(*trigger, name)?;
            if callbacks.is_empty() {
                return Ok(Some(pcx_script::ScriptCall::Return(Value::Null)));
            }
            // Actions run as one new thread; a sleep parks it and the caller continues.
            self.enter_spawned_thread();
            self.trigger_runtime
                .as_mut()
                .expect("checked runtime")
                .active = Some(*trigger);
            return Ok(Some(pcx_script::ScriptCall::Spawn(callbacks)));
        }
        let mut evaluation = self.trigger_condition_evaluation(*trigger)?;
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(name, Failure::Budget("nested trigger callbacks")));
        }
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        let previous = self
            .trigger_runtime
            .as_ref()
            .expect("checked runtime")
            .active;
        let Some(function) =
            self.advance_trigger_conditions(&mut evaluation, true, "TriggerEvaluate")?
        else {
            return Ok(Some(pcx_script::ScriptCall::Return(Value::Bool(
                evaluation.accepted,
            ))));
        };
        let state = self.trigger_runtime.as_mut().expect("checked runtime");
        state.active = Some(*trigger);
        // Push the trigger frame underneath any BoolExpr frame pushed by advance_trigger_conditions.
        let insert_at = if matches!(self.callbacks.last(), Some(NativeCallback::BoolExpr(_))) {
            self.callbacks.len() - 1
        } else {
            self.callbacks.len()
        };
        self.callbacks.insert(
            insert_at,
            NativeCallback::Trigger(DirectCall {
                previous,
                evaluation,
            }),
        );
        Ok(Some(pcx_script::ScriptCall::Call(function)))
    }

    pub(crate) fn trigger_condition_evaluation(
        &self,
        trigger: HandleId,
    ) -> Result<ConditionEvaluation, Error> {
        self.trigger_enabled(trigger)?;
        Ok(ConditionEvaluation {
            trigger,
            next: self.next_trigger_condition(trigger, 0),
            accepted: true,
        })
    }

    pub(crate) fn trigger_actions(
        &self,
        trigger: HandleId,
        name: &str,
    ) -> Result<Vec<FunctionId>, Error> {
        let mut actions = Vec::new();
        for entry in &self.inner.arena {
            if let Entry::TriggerAction {
                trigger: owner,
                function,
            } = entry
                && *owner == trigger
            {
                actions
                    .try_reserve(1)
                    .map_err(|_| self.inner.error(name, Failure::Capacity))?;
                actions.push(*function);
            }
        }
        Ok(actions)
    }

    fn next_trigger_condition(&self, trigger: HandleId, start: usize) -> Option<usize> {
        self.inner
            .arena
            .iter()
            .enumerate()
            .skip(start)
            .find_map(|(index, entry)| {
                matches!(entry, Entry::TriggerCondition(record) if record.trigger == trigger)
                    .then_some(index)
            })
    }

    fn trigger_condition_function(&self, index: usize, name: &str) -> Result<FunctionId, Error> {
        let Some(Entry::TriggerCondition(record)) = self.inner.arena.get(index) else {
            return Err(self.inner.error(name, Failure::Identity));
        };
        match self.inner.entry(record.condition)? {
            Entry::Condition { .. } => Ok(self.condition_callback(record.condition)?.function),
            Entry::Filter { .. } => Ok(self.filter_callback(record.condition)?.function),
            _ => Err(self.inner.error(name, Failure::WrongFamily)),
        }
    }

    fn advance_trigger_conditions(
        &mut self,
        evaluation: &mut ConditionEvaluation,
        initial: bool,
        name: &'static str,
    ) -> Result<Option<FunctionId>, Error> {
        evaluation.accepted &= initial;
        // Native trigger condition lists evaluate every remaining condition (ANDing results),
        // unlike `And(a, b)` combinators which short-circuit.
        loop {
            let Some(index) = evaluation.next else {
                return Ok(None);
            };
            if matches!(
                self.inner.arena.get(index),
                Some(Entry::DeadTriggerCondition)
            ) {
                evaluation.accepted = false;
                evaluation.next = None;
                return Ok(None);
            }
            let Some(Entry::TriggerCondition(record)) = self.inner.arena.get(index) else {
                return Err(self.inner.error(name, Failure::Identity));
            };
            let expr = self.resolve_boolexpr(record.condition, name)?;
            evaluation.next = self.next_trigger_condition(evaluation.trigger, index + 1);
            match self.start_boolexpr(&expr, name)? {
                super::boolexpr_combinators::BoolExprStart::Call(function) => {
                    return Ok(Some(function));
                }
                super::boolexpr_combinators::BoolExprStart::Immediate(result) => {
                    evaluation.accepted &= result;
                }
            }
        }
    }

    pub(super) fn continue_trigger_call(
        &mut self,
        value: Value,
    ) -> Result<pcx_script::ScriptCall, Error> {
        let name = "trigger callback";
        if self.trigger_runtime.is_none() {
            return Err(self.inner.error(name, Failure::TriggerState("no runtime")));
        }
        let Value::Bool(accepted) = value else {
            return Err(self.inner.error(
                name,
                Failure::TriggerState("condition did not return boolean"),
            ));
        };
        let mut evaluation = match self.callbacks.last() {
            Some(NativeCallback::Trigger(frame)) => frame.evaluation,
            _ => {
                return Err(self
                    .inner
                    .error(name, Failure::TriggerState("no active call")));
            }
        };
        let next = self.advance_trigger_conditions(&mut evaluation, accepted, name)?;
        // Locate Trigger frame (it may now sit directly below a newly pushed BoolExpr frame).
        let trigger_pos = self
            .callbacks
            .iter()
            .rposition(|frame| matches!(frame, NativeCallback::Trigger(_)))
            .expect("active trigger call");
        let NativeCallback::Trigger(frame) = &mut self.callbacks[trigger_pos] else {
            unreachable!("active trigger call");
        };
        frame.evaluation = evaluation;
        if let Some(function) = next {
            return Ok(pcx_script::ScriptCall::Call(function));
        }
        let Some(NativeCallback::Trigger(frame)) = self.callbacks.pop() else {
            unreachable!("active trigger call");
        };
        self.trigger_runtime
            .as_mut()
            .expect("checked runtime")
            .active = frame.previous;
        Ok(pcx_script::ScriptCall::Return(Value::Bool(
            frame.evaluation.accepted,
        )))
    }

    pub(super) fn abort_native_callbacks(&mut self) {
        while let Some(frame) = self.callbacks.pop() {
            if let NativeCallback::Trigger(frame) = frame
                && let Some(state) = self.trigger_runtime.as_mut()
            {
                state.active = frame.previous;
            }
        }
    }
}
