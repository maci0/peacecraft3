//! Source-bound player-state subscriptions. Registration seeds the observed
//! value. The central player-state mutation path queues qualifying changes as
//! they happen; a boundary poll catches effective changes computed outside that
//! path, such as live food.
use super::super::{ConditionEvaluation, SynchronousDelivery, SynchronousFrame};
use super::{Entry, Error, Failure, ObjectHost};
use pcx_script::{HandleId, ScriptCall, Value};
pub(super) const REGISTER: &str = "TriggerRegisterPlayerStateEvent";

const SET: &str = "SetPlayerState";
const CONVERT_EVENT: &str = "ConvertPlayerEvent";
const LIMIT_EVENT: &str = "EVENT_PLAYER_STATE_LIMIT";

impl ObjectHost {
    pub(crate) fn synchronous_frame_depth(&self) -> usize {
        self.synchronous_frames.len()
    }

    /// Intercept an admitted `SetPlayerState` so its callbacks run before the
    /// native returns. Events stay routed through the shared delivery context.
    pub(crate) fn begin_synchronous_player_state_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, Error> {
        if name != SET
            || self.triggers.as_ref().is_none_or(|admitted| {
                admitted.player_state_event_limit.is_none()
                    || admitted.player_state_registrations.is_empty()
            })
        {
            return Ok(None);
        }
        self.prepare_synchronous_frame(SET)?;
        self.begin_synchronous_delivery();
        let result = self.request_player_state(args);
        let Some(events) = self.take_synchronous_delivery() else {
            return Err(self.inner.error(
                "synchronous event delivery",
                Failure::TriggerState("synchronous batch disappeared"),
            ));
        };
        result?;
        self.begin_synchronous_events(events).map(Some)
    }

    pub(crate) fn prepare_synchronous_frame(&mut self, source: &str) -> Result<(), Error> {
        if self.synchronous_frames.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(source, Failure::Budget("nested synchronous callbacks")));
        }
        self.synchronous_frames
            .try_reserve(1)
            .map_err(|_| self.inner.error(source, Failure::Capacity))
    }

    pub(crate) fn begin_synchronous_events(
        &mut self,
        events: std::collections::VecDeque<super::super::event_delivery::FiredEvent>,
    ) -> Result<ScriptCall, Error> {
        self.begin_synchronous_events_with_result(events, Value::Null)
    }

    pub(crate) fn begin_synchronous_events_with_result(
        &mut self,
        events: std::collections::VecDeque<super::super::event_delivery::FiredEvent>,
        result: Value,
    ) -> Result<ScriptCall, Error> {
        if events.is_empty() {
            return Ok(ScriptCall::Return(result));
        }
        self.synchronous_frames.push(SynchronousFrame {
            result,
            events,
            active: false,
            spawn_depth: 0,
            callback_depth: 0,
            conditions: None,
        });
        self.begin_next_synchronous_event()
    }

    fn begin_next_synchronous_event(&mut self) -> Result<ScriptCall, Error> {
        loop {
            let Some(event) = self
                .synchronous_frames
                .last_mut()
                .and_then(|frame| frame.events.pop_front())
            else {
                let result = self
                    .synchronous_frames
                    .pop()
                    .map_or(Value::Null, |frame| frame.result);
                return Ok(ScriptCall::Return(result));
            };
            let filter = event.filter;
            let Some(delivery) = self.begin_player_state_fired_event(&event)? else {
                continue;
            };
            self.synchronous_frames
                .last_mut()
                .expect("active state call")
                .active = true;
            if let Some(filter) = filter {
                let frame = self
                    .synchronous_frames
                    .last_mut()
                    .expect("active state call");
                frame.callback_depth = self.callbacks.len();
                frame.conditions = Some(SynchronousDelivery::Filter {
                    trigger: delivery.trigger,
                });
                return Ok(ScriptCall::Call(filter));
            }
            self.record_trigger_eval(delivery.trigger);
            let evaluation = self.trigger_condition_evaluation(delivery.trigger)?;
            if let Some(call) = self.advance_synchronous_conditions(evaluation, true)? {
                return Ok(call);
            }
        }
    }

    fn advance_synchronous_conditions(
        &mut self,
        mut evaluation: ConditionEvaluation,
        value: bool,
    ) -> Result<Option<ScriptCall>, Error> {
        if let Some(function) = evaluation.advance(self, value)? {
            let frame = self
                .synchronous_frames
                .last_mut()
                .expect("active state call");
            frame.callback_depth = self.callbacks.len();
            frame.conditions = Some(SynchronousDelivery::Conditions(evaluation));
            return Ok(Some(ScriptCall::Call(function)));
        }
        self.finish_synchronous_conditions(evaluation.trigger(), evaluation.accepted)
    }

    fn finish_synchronous_conditions(
        &mut self,
        trigger: HandleId,
        accepted: bool,
    ) -> Result<Option<ScriptCall>, Error> {
        self.synchronous_frames
            .last_mut()
            .expect("active state call")
            .conditions = None;
        let actions = if accepted {
            self.record_trigger_exec(trigger);
            self.trigger_actions(trigger, "synchronous event actions")?
        } else {
            Vec::new()
        };
        if actions.is_empty() {
            self.finish_fired_event();
            self.synchronous_frames
                .last_mut()
                .expect("active state call")
                .active = false;
            Ok(None)
        } else {
            let depth = self.spawned_thread_depth();
            self.synchronous_frames
                .last_mut()
                .expect("active state call")
                .spawn_depth = depth;
            self.enter_spawned_thread();
            Ok(Some(ScriptCall::Spawn(actions)))
        }
    }

    pub(crate) fn continue_synchronous_call(&mut self, value: Value) -> Result<ScriptCall, Error> {
        let fail = |reason| self.inner.error("synchronous event delivery", reason);
        let Value::Bool(accepted) = value else {
            return Err(fail(Failure::TriggerState(
                "event filter or condition did not return boolean",
            )));
        };
        let frame = self
            .synchronous_frames
            .last_mut()
            .and_then(|frame| frame.conditions.take())
            .ok_or_else(|| {
                self.inner.error(
                    "synchronous event delivery",
                    Failure::TriggerState("no active delivery"),
                )
            })?;
        let call = match frame {
            SynchronousDelivery::Filter { trigger } if !accepted => {
                self.finish_synchronous_conditions(trigger, false)?
            }
            SynchronousDelivery::Filter { trigger } => {
                self.record_trigger_eval(trigger);
                let evaluation = self.trigger_condition_evaluation(trigger)?;
                self.advance_synchronous_conditions(evaluation, true)?
            }
            SynchronousDelivery::Conditions(evaluation) => {
                self.advance_synchronous_conditions(evaluation, accepted)?
            }
        };
        match call {
            Some(call) => Ok(call),
            None => self.begin_next_synchronous_event(),
        }
    }

    pub(crate) fn after_synchronous_spawn(&mut self) -> Result<Option<ScriptCall>, Error> {
        let depth = self.spawned_thread_depth();
        if self.synchronous_frames.last().is_none_or(|frame| {
            !frame.active || frame.conditions.is_some() || depth != frame.spawn_depth
        }) {
            return Ok(None);
        }
        self.finish_fired_event();
        self.synchronous_frames
            .last_mut()
            .expect("active state call")
            .active = false;
        self.begin_next_synchronous_event().map(Some)
    }

    #[cfg(test)]
    pub(crate) fn test_synchronous_frame_limit(&mut self) {
        for _ in self.synchronous_frames.len()..pcx_script::eval::MAX_CALL_DEPTH as usize {
            self.synchronous_frames.push(SynchronousFrame {
                result: Value::Null,
                events: Default::default(),
                active: false,
                spawn_depth: 0,
                callback_depth: 0,
                conditions: None,
            });
        }
    }

    pub(crate) fn abort_synchronous_delivery(&mut self) {
        self.abort_synchronous_delivery_to(0);
    }
    pub(crate) fn abort_synchronous_delivery_to(&mut self, depth: usize) {
        while self.synchronous_frames.len() > depth {
            let frame = self
                .synchronous_frames
                .pop()
                .expect("owned synchronous frame");
            if frame.active {
                self.finish_fired_event();
            }
            for event in frame.events {
                self.settle_autocast_event(event.subject.autocast);
            }
        }
    }
}

const CONVERT_STATE: &str = "ConvertPlayerState";
const CONVERT_LIMIT: &str = "ConvertLimitOp";
const RESPONSE: &str = "GetEventPlayerState";
pub(super) const LIMIT_OPS: [&str; 6] = [
    "LESS_THAN",
    "LESS_THAN_OR_EQUAL",
    "EQUAL",
    "GREATER_THAN_OR_EQUAL",
    "GREATER_THAN",
    "NOT_EQUAL",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerStateEventRegistration {
    pub trigger: HandleId,
    pub player: HandleId,
    pub state: HandleId,
    pub state_value: i32,
    pub limitop: HandleId,
    pub limitop_value: i32,
    pub limit: f32,
    /// Most recently observed value; seeded at registration without firing.
    pub last: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Comparison {
    LessThan,
    LessThanOrEqual,
    Equal,
    GreaterThanOrEqual,
    GreaterThan,
    NotEqual,
}

/// One registration whose observed snapshot a prepared change will update, with
/// the decision already made from the pre-change state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlayerStateEventUpdate {
    index: usize,
    trigger: HandleId,
    state_handle: HandleId,
    fire: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlayerStateChange {
    player: HandleId,
    current: i32,
    event: HandleId,
    updates: Vec<PlayerStateEventUpdate>,
}

impl PlayerStateChange {
    pub(crate) fn event_count(&self) -> usize {
        self.updates.iter().filter(|update| update.fire).count()
    }
}

impl Comparison {
    pub(super) fn at(index: usize) -> Option<Self> {
        Some(match index {
            0 => Self::LessThan,
            1 => Self::LessThanOrEqual,
            2 => Self::Equal,
            3 => Self::GreaterThanOrEqual,
            4 => Self::GreaterThan,
            5 => Self::NotEqual,
            _ => return None,
        })
    }
    pub(super) fn holds(self, value: impl Into<f64>, limit: impl Into<f64>) -> bool {
        let (value, limit) = (value.into(), limit.into());
        match self {
            Self::LessThan => value < limit,
            Self::LessThanOrEqual => value <= limit,
            Self::Equal => value == limit,
            Self::GreaterThanOrEqual => value >= limit,
            Self::GreaterThan => value > limit,
            Self::NotEqual => value != limit,
        }
    }
}

impl ObjectHost {
    /// Admit the selected player-state and limitop conversion domains on the
    /// existing trigger arena. No comparison or delivery is installed here.
    pub fn with_player_state_events(mut self, max_records: usize) -> Result<Self, Error> {
        let fail = |reason| self.inner.error(REGISTER, reason);
        let admitted = self.admitted_triggers()?;
        if admitted.player_state_event_limit.is_some() {
            return Err(fail(Failure::TriggerState(
                "player state events already admitted",
            )));
        }
        std::alloc::Layout::array::<PlayerStateEventRegistration>(max_records)
            .map_err(|_| fail(Failure::Capacity))?;
        Self::contract(
            &self.inner,
            REGISTER,
            &["trigger", "player", "playerstate", "limitop", "real"],
            "event",
            false,
            Some("event"),
        )?;
        let program = &self.inner.program;
        let source = &program
            .natives()
            .get(REGISTER)
            .ok_or_else(|| fail(Failure::Signature))?
            .source;
        for name in ["CreateTrigger", "Player"] {
            if program
                .natives()
                .get(name)
                .is_none_or(|n| &n.source != source)
            {
                return Err(fail(Failure::Source));
            }
        }
        for (native, kind) in [
            (CONVERT_STATE, "playerstate"),
            (CONVERT_LIMIT, "limitop"),
            (CONVERT_EVENT, "playerevent"),
        ] {
            Self::contract(&self.inner, native, &["integer"], kind, true, None)?;
            let conversion = self
                .inner
                .conversions
                .get(native)
                .ok_or_else(|| fail(Failure::Signature))?;
            if conversion.kind != kind
                || &conversion.source != source
                || conversion.domain.is_empty()
                || program
                    .natives()
                    .get(native)
                    .is_none_or(|n| &n.source != source)
            {
                return Err(self.inner.error(native, Failure::Source));
            }
        }
        for name in ["playerstate", "limitop", "playerevent"] {
            let mut current = name;
            for _ in 0..=program.types().count() {
                if current == "handle" {
                    break;
                }
                let ty = program
                    .types()
                    .find(|ty| ty.name == current)
                    .ok_or_else(|| fail(Failure::Signature))?;
                if &ty.source != source {
                    return Err(fail(Failure::Source));
                }
                current = &ty.parent;
            }
            if current != "handle" {
                return Err(fail(Failure::Signature));
            }
        }
        if let Some(native) = program.natives().get(RESPONSE) {
            Self::contract(&self.inner, RESPONSE, &[], "playerstate", true, None)?;
            if &native.source != source {
                return Err(self.inner.error(RESPONSE, Failure::Source));
            }
        }
        let mut ops = [0; LIMIT_OPS.len()];
        for (value, name) in ops.iter_mut().zip(LIMIT_OPS) {
            *value = self.source_constant_enumerand(name, "limitop")?;
        }
        if ops
            .iter()
            .enumerate()
            .any(|(index, value)| ops[..index].contains(value))
        {
            return Err(fail(Failure::TriggerState(
                "player state limit operations are not distinct",
            )));
        }
        let event_enumerand = self.source_constant_enumerand(LIMIT_EVENT, "playerevent")?;
        if self
            .triggers
            .as_mut()
            .ok_or_else(|| fail(Failure::TriggerState("not admitted")))?
            .player_state_registrations
            .try_reserve_exact(max_records)
            .is_err()
        {
            return Err(fail(Failure::Capacity));
        }
        let admitted = self
            .triggers
            .as_mut()
            .ok_or_else(|| fail(Failure::TriggerState("not admitted")))?;
        let player_state_event = match self
            .inner
            .convert_for(CONVERT_EVENT, &[Value::Int(event_enumerand)])
            .map_err(|e| self.inner.error(LIMIT_EVENT, e.failure))?
        {
            Value::Handle(event) => event,
            _ => return Err(self.inner.error(REGISTER, Failure::Signature)),
        };
        admitted.player_state_event_limit = Some(max_records);
        admitted.player_state_ops = Some(ops);
        admitted.player_state_event = Some(player_state_event);
        Ok(self)
    }

    pub fn retained_player_state_events(&self) -> Result<usize, Error> {
        let admitted = self.admitted_triggers()?;
        if admitted.player_state_event_limit.is_none() {
            return Err(self.inner.error(
                REGISTER,
                Failure::TriggerState("player state events not admitted"),
            ));
        }
        Ok(admitted.retained_player_state_events)
    }

    pub fn player_state_event_registration(
        &self,
        id: HandleId,
    ) -> Result<PlayerStateEventRegistration, Error> {
        self.retained_player_state_events()?;
        match self
            .inner
            .entry(id)
            .map_err(|e| self.inner.error(REGISTER, e.failure))?
        {
            Entry::RegisteredPlayerStateEvent(record) => Ok(*record),
            _ => Err(self.inner.error(REGISTER, Failure::WrongFamily)),
        }
    }

    pub(super) fn register_player_state_event(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |reason| self.inner.error(REGISTER, reason);
        let [
            Value::Handle(trigger),
            Value::Handle(player),
            Value::Handle(state),
            Value::Handle(limitop),
            limit,
        ] = args
        else {
            return Err(fail(Failure::TriggerState(
                "expected trigger, player, player state, limitop and real threshold",
            )));
        };
        if !matches!(
            self.inner.entry(*trigger).map_err(|e| fail(e.failure))?,
            Entry::Trigger { .. }
        ) || !matches!(
            self.inner.entry(*player).map_err(|e| fail(e.failure))?,
            Entry::Player { .. }
        ) {
            return Err(fail(Failure::WrongFamily));
        }
        let state_value = self
            .inner
            .symbolic_value(*state, "playerstate")
            .map_err(|e| fail(e.failure))?;
        if !self
            .inner
            .conversions
            .get(CONVERT_STATE)
            .is_some_and(|c| c.domain.contains(&state_value))
        {
            return Err(fail(Failure::OutsideDomain(state_value)));
        }
        let limitop_value = self
            .inner
            .symbolic_value(*limitop, "limitop")
            .map_err(|e| fail(e.failure))?;
        let admitted = self.admitted_triggers()?;
        let ops = admitted
            .player_state_ops
            .ok_or_else(|| fail(Failure::TriggerState("player state events not admitted")))?;
        if !ops.contains(&limitop_value) {
            return Err(fail(Failure::OutsideDomain(limitop_value)));
        }
        let limit = limit
            .as_real()
            .filter(|v| v.is_finite())
            .ok_or_else(|| fail(Failure::TriggerState("finite real threshold required")))?;
        let last = self
            .player_state_value(*player, *state)?
            .ok_or_else(|| fail(Failure::TriggerState("initial player state is unsupported")))?;
        let admitted = self.admitted_triggers()?;
        let max = admitted
            .player_state_event_limit
            .ok_or_else(|| fail(Failure::TriggerState("player state events not admitted")))?;
        if admitted.retained_player_state_events >= max {
            return Err(fail(Failure::Budget("player state event registration")));
        }
        let record = PlayerStateEventRegistration {
            trigger: *trigger,
            player: *player,
            state: *state,
            state_value,
            limitop: *limitop,
            limitop_value,
            limit,
            last,
        };
        let id = self
            .inner
            .allocate(Entry::RegisteredPlayerStateEvent(record), REGISTER)?;
        let admitted = self.triggers.as_mut().expect("admitted above");
        admitted.retained_player_state_events += 1;
        admitted.player_state_registrations.push(id);
        Ok(Value::Handle(id))
    }

    fn player_state_registration_id(&self, slot: usize) -> Result<HandleId, Error> {
        self.admitted_triggers()?
            .player_state_registrations
            .get(slot)
            .copied()
            .ok_or_else(|| {
                self.inner.error(
                    REGISTER,
                    Failure::TriggerState("registration index is inconsistent"),
                )
            })
    }

    fn player_state_record(&self, id: HandleId) -> Result<PlayerStateEventRegistration, Error> {
        match self
            .inner
            .entry(id)
            .map_err(|e| self.inner.error(REGISTER, e.failure))?
        {
            Entry::RegisteredPlayerStateEvent(record) => Ok(*record),
            _ => Err(self.inner.error(REGISTER, Failure::WrongFamily)),
        }
    }

    fn player_state_comparison(
        &self,
        ops: [i32; 6],
        limitop_value: i32,
    ) -> Result<Comparison, Error> {
        let Some(index) = ops.iter().position(|value| *value == limitop_value) else {
            return Err(self
                .inner
                .error(REGISTER, Failure::OutsideDomain(limitop_value)));
        };
        Comparison::at(index).ok_or_else(|| self.inner.error(REGISTER, Failure::Signature))
    }

    /// Reserves the event queue for every registration that would fire at
    /// `current`. Call before changing the effective value so a capacity
    /// failure leaves both the value and the observed snapshots unchanged.
    pub(crate) fn prepare_player_state_change(
        &mut self,
        player: HandleId,
        state: i32,
        current: i32,
    ) -> Result<Option<PlayerStateChange>, Error> {
        self.prepare_player_state_change_reserving(player, state, current, 0)
    }

    /// Like [`Self::prepare_player_state_change`], but reserves one combined
    /// block for `pending` events that will be queued before this change commits.
    /// Reserving separately would only guarantee space for the larger of the two.
    ///
    /// The `pending` block is reserved even when no player-state trigger can
    /// observe the change, so the caller's own event writes never allocate.
    pub(crate) fn prepare_player_state_change_reserving(
        &mut self,
        player: HandleId,
        state: i32,
        current: i32,
        pending: usize,
    ) -> Result<Option<PlayerStateChange>, Error> {
        let [change] =
            self.prepare_player_state_changes_reserving(player, [(state, current)], pending)?;
        Ok(change)
    }

    /// Prepare several effective-value changes for one player under a single
    /// event reservation. Both rows are prepared before either value is
    /// written, so a capacity refusal leaves rows, snapshots and queued events
    /// unchanged even when both changes would fire.
    pub(crate) fn prepare_player_state_changes_reserving<const N: usize>(
        &mut self,
        player: HandleId,
        changes: [(i32, i32); N],
        pending: usize,
    ) -> Result<[Option<PlayerStateChange>; N], Error> {
        self.prepare_player_state_changes_after_reserving(player, changes, pending, &[])
    }

    pub(crate) fn prepare_player_state_changes_after_reserving<const N: usize>(
        &mut self,
        player: HandleId,
        changes: [(i32, i32); N],
        pending: usize,
        prior: &[Option<&PlayerStateChange>],
    ) -> Result<[Option<PlayerStateChange>; N], Error> {
        let ops = self
            .triggers
            .as_ref()
            .and_then(|admitted| admitted.player_state_ops);
        let Some(ops) = ops else {
            self.reserve_event_delivery(pending)?;
            return Ok(std::array::from_fn(|_| None));
        };
        let admitted = self.admitted_triggers()?;
        let event = admitted.player_state_event.ok_or_else(|| {
            self.inner.error(
                REGISTER,
                Failure::TriggerState("player state event is not admitted"),
            )
        })?;
        let registrations = admitted.player_state_registrations.len();
        let mut prepared: [Option<PlayerStateChange>; N] = std::array::from_fn(|_| None);
        let mut total: usize = pending;
        for (change, (state, current)) in prepared.iter_mut().zip(changes) {
            let mut updates = Vec::new();
            let mut count: usize = 0;
            for slot in 0..registrations {
                let id = self.player_state_registration_id(slot)?;
                let record = self.player_state_record(id)?;
                let index = usize::try_from(id.token() - 1)
                    .map_err(|_| self.inner.error(REGISTER, Failure::Identity))?;
                let last = prior
                    .iter()
                    .flatten()
                    .rev()
                    .find(|change| change.updates.iter().any(|update| update.index == index))
                    .map_or(record.last, |change| change.current);
                if record.player != player || record.state_value != state || last == current {
                    continue;
                }
                let fire = self
                    .player_state_comparison(ops, record.limitop_value)?
                    .holds(current, record.limit);
                if fire {
                    count += 1;
                }
                if updates.len() == updates.capacity() {
                    updates
                        .try_reserve(1)
                        .map_err(|_| self.inner.error(REGISTER, Failure::Capacity))?;
                }
                updates.push(PlayerStateEventUpdate {
                    index,
                    trigger: record.trigger,
                    state_handle: record.state,
                    fire,
                });
            }
            total = total
                .checked_add(count)
                .ok_or_else(|| self.inner.error(REGISTER, Failure::Capacity))?;
            *change = Some(PlayerStateChange {
                player,
                current,
                event,
                updates,
            });
        }
        self.reserve_event_delivery(total)?;
        Ok(prepared)
    }

    /// Records the new effective value for every prepared registration and
    /// pushes the events reserved by [`Self::prepare_player_state_change`].
    /// Every fallible lookup and comparison happened during preparation, so the
    /// caller can run this after its other writes without a failure path.
    pub(crate) fn commit_player_state_change(&mut self, change: PlayerStateChange) {
        for update in change.updates {
            if let Entry::RegisteredPlayerStateEvent(stored) = &mut self.inner.arena[update.index] {
                stored.last = change.current;
            }
            if update.fire {
                self.push_reserved_event(
                    update.trigger,
                    None,
                    super::super::EventSubject {
                        player: Some(change.player),
                        player_state: Some(update.state_handle),
                        ..Default::default()
                    },
                    Some(change.event),
                );
            }
        }
    }

    /// Queue one event per registration whose effective value changed outside
    /// the central mutation path and whose selected comparison now holds.
    pub fn poll_player_state_events(&mut self, work: &mut usize) -> Result<usize, Error> {
        let (ops, event, registrations) = {
            let Some(admitted) = self.triggers.as_ref() else {
                return Ok(0);
            };
            let Some(ops) = admitted.player_state_ops else {
                return Ok(0);
            };
            let event = admitted.player_state_event.ok_or_else(|| {
                self.inner.error(
                    REGISTER,
                    Failure::TriggerState("player state event is not admitted"),
                )
            })?;
            (ops, event, admitted.player_state_registrations.len())
        };
        let mut fired = 0;
        for slot in 0..registrations {
            *work = work.checked_sub(1).ok_or_else(|| {
                self.inner
                    .error(REGISTER, Failure::Budget("player state scan"))
            })?;
            let id = self.player_state_registration_id(slot)?;
            let record = self.player_state_record(id)?;
            let current = self
                .player_state_value(record.player, record.state)?
                .ok_or_else(|| {
                    self.inner.error(
                        REGISTER,
                        Failure::TriggerState("observed player state is unsupported"),
                    )
                })?;
            if current == record.last {
                continue;
            }
            let comparison = self.player_state_comparison(ops, record.limitop_value)?;
            if comparison.holds(current, record.limit) {
                self.queue_event(
                    record.trigger,
                    None,
                    super::super::EventSubject {
                        player: Some(record.player),
                        player_state: Some(record.state),
                        ..Default::default()
                    },
                    Some(event),
                )?;
                fired += 1;
            }
            match self.inner.entry_mut(id) {
                Ok(Entry::RegisteredPlayerStateEvent(stored)) => stored.last = current,
                Ok(_) => return Err(self.inner.error(REGISTER, Failure::WrongFamily)),
                Err(e) => return Err(self.inner.error(REGISTER, e.failure)),
            }
        }
        Ok(fired)
    }
}
