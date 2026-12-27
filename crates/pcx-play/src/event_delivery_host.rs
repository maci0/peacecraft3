//! Fired trigger events and their event-response context. Engine changes
//! (region membership, deaths) queue events; the session delivers them at
//! script boundaries in firing order: filter, enabled check, conditions, then
//! actions as one thread. Player-state changes admitted by
//! `with_player_state_events` deliver before `SetPlayerState` returns,
//! including nested mutations inside trigger callbacks. Other events defer to
//! the next boundary. Player-state callback ordering is covered by the native
//! nested-mutation and sleeping-action observations.
use super::{Entry, Error, Failure, NativeCallback, ObjectHost, TriggerDelivery};
use pcx_script::{HandleId, ScriptCall, Value, value::FunctionId};
use std::collections::{BTreeSet, VecDeque};

/// Event responses readable by the delivered thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventSubject {
    pub unit: Option<HandleId>,
    pub item: Option<HandleId>,
    /// Killing or attacking unit.
    pub source: Option<HandleId>,
    pub destructable: Option<HandleId>,
    pub dialog: Option<HandleId>,
    pub button: Option<HandleId>,
    /// Previous owner when an ownership-change event fired (`GetChangingUnitPrevOwner`).
    pub prev_owner: Option<HandleId>,
    pub player: Option<HandleId>,
    /// Player state whose change fired the event (`GetEventPlayerState`).
    pub player_state: Option<HandleId>,
    /// Unit state whose change fired the event (`GetEventUnitState`).
    pub unit_state: Option<HandleId>,
    /// Target of the spell whose effect fired the event (`GetSpellTargetUnit`).
    pub spell_target: Option<HandleId>,
    pub spell_ability: Option<i32>,
    pub issued_order: Option<i32>,
    /// Research rawcode when a research event fired (`GetResearched`).
    pub researched: Option<i32>,
    /// Reviving hero handle when a hero revive event fired (`GetRevivingUnit`).
    pub reviving: Option<HandleId>,
    pub autocast: Option<(HandleId, u64)>,
    pub mirror: Option<super::unit_mirror_image::MirrorEventContext>,
    pub slow: Option<super::unit_curse::slow::Context>,
    pub morph: Option<super::unit_morph::Context>,
    /// Shop sale in progress: the seller and the sold item, set only by a queued sale.
    pub sale: Option<SaleContext>,
    /// Buying unit on sell/pawn events (`GetBuyingUnit`).
    pub buyer: Option<HandleId>,
    /// Sold unit on `EVENT_*_UNIT_SELL` events (`GetSoldUnit`).
    pub sold_unit: Option<HandleId>,
    pub summon: Option<SummonContext>,
    pub hero: Option<HeroEvent>,
    pub trained: Option<HandleId>,
    pub trained_type: Option<i32>,
    pub construction: Option<super::unit_construction::Context>,
    /// Damage amount of the active damage event (`GetEventDamage`), stored as `f32` bits.
    pub damage_bits: Option<u32>,
}

/// Units captured when a summoning effect creates a unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SummonContext {
    pub summoner: HandleId,
    pub summoned: HandleId,
}

/// Hero-specific responses captured when the change fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeroEvent {
    Level,
    Skill { ability: i32, level: i32 },
}

/// One completed sale, delivered to its sell-event triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaleContext {
    pub shop: HandleId,
    pub item: HandleId,
}

#[derive(Debug)]
pub struct FiredEvent {
    pub trigger: HandleId,
    pub filter: Option<FunctionId>,
    pub subject: EventSubject,
    event: Option<HandleId>,
    pub(crate) region: bool,
}

#[derive(Default)]
pub(super) struct Delivery {
    queue: VecDeque<FiredEvent>,
    /// Events queued by a synchronous mutation, delivered before its native returns.
    synchronous: Option<VecDeque<FiredEvent>>,
    pub(super) subject: EventSubject,
    active: bool,
    previous: Vec<DeliveryContext>,
    /// Region registrations by arena event handle, with the units inside.
    region_members: BTreeSet<(HandleId, HandleId)>,
    /// Timer-observed movement waits for its physical notification boundary.
    region_interpolated: BTreeSet<HandleId>,
    region_mutation: Option<VecDeque<FiredEvent>>,
    save_basic_filename: Option<String>,
}

pub(super) struct RegionFilterFrame {
    result: Value,
    events: VecDeque<FiredEvent>,
    pub(super) active: Option<FiredEvent>,
}

struct DeliveryContext {
    trigger: Option<HandleId>,
    event: Option<HandleId>,
    subject: EventSubject,
    active: bool,
}

const RESPONSES: [&str; 41] = [
    "GetBuyingUnit",
    "GetConstructingStructure",
    "GetConstructedStructure",
    "GetCancelledStructure",
    "GetTrainedUnit",
    "GetTrainedUnitType",
    "GetSummoningUnit",
    "GetSummonedUnit",
    "GetLevelingUnit",
    "GetLearningUnit",
    "GetLearnedSkill",
    "GetLearnedSkillLevel",
    "GetSpellTargetUnit",
    "GetSpellAbilityId",
    "GetIssuedOrderId",
    "GetOrderedUnit",
    "GetChangingUnit",
    "GetChangingUnitPrevOwner",
    "GetResearched",
    "GetRevivingUnit",
    "GetSaveBasicFilename",
    "GetSpellAbilityUnit",
    "GetTriggerUnit",
    "GetSellingUnit",
    "GetSoldItem",
    "GetSoldUnit",
    "GetManipulatedItem",
    "GetManipulatingUnit",
    "GetEnteringUnit",
    "GetLeavingUnit",
    "GetDyingUnit",
    "GetKillingUnit",
    "GetAttacker",
    "GetClickedDialog",
    "GetClickedButton",
    "GetTriggerPlayer",
    "GetEventDamage",
    "GetEventPlayerState",
    "GetEventUnitState",
    "GetTriggerWidget",
    "GetTriggerDestructable",
];

impl ObjectHost {
    pub(crate) fn event_callback_depth(&self) -> usize {
        self.events.previous.len()
    }
    fn pending_region_filters(&self) -> usize {
        self.events
            .region_mutation
            .as_ref()
            .map_or(0, VecDeque::len)
            + self
                .callbacks
                .iter()
                .map(|frame| match frame {
                    NativeCallback::Region(frame) => {
                        frame.events.len() + usize::from(frame.active.is_some())
                    }
                    _ => 0,
                })
                .sum::<usize>()
    }

    pub(super) fn reserve_game_event_delivery(&mut self, count: usize) -> Result<(), Error> {
        let pending = self
            .events
            .queue
            .len()
            .checked_add(self.events.synchronous.as_ref().map_or(0, |q| q.len()))
            .and_then(|n| n.checked_add(self.pending_region_filters()));
        if pending
            .and_then(|n| n.checked_add(count))
            .is_none_or(|n| n > self.inner.max_handles)
        {
            return Err(self.inner.error(
                "game event delivery",
                Failure::Budget("pending game events"),
            ));
        }
        self.reserve_event_delivery(count)
    }

    pub(crate) fn has_queued_region_events(&self) -> bool {
        self.events.queue.iter().any(|event| event.region)
    }

    pub(crate) fn has_queued_training_events(&self) -> bool {
        self.events
            .queue
            .iter()
            .any(|event| event.subject.trained_type.is_some())
    }
    pub(super) fn reserve_event_delivery(&mut self, count: usize) -> Result<(), Error> {
        let queue = match &mut self.events.synchronous {
            Some(queue) => queue,
            None => &mut self.events.queue,
        };
        queue
            .try_reserve(count)
            .map_err(|_| self.inner.error("event delivery", Failure::Capacity))
    }
    /// Route events queued by the current mutation into a synchronous batch.
    pub(super) fn begin_synchronous_delivery(&mut self) {
        self.events.synchronous = Some(VecDeque::new());
    }
    pub(super) fn take_synchronous_delivery(&mut self) -> Option<VecDeque<FiredEvent>> {
        self.events.synchronous.take()
    }
    /// Capacity of the queue a mutation would reserve in, for allocation tests.
    #[cfg(test)]
    pub(crate) fn event_queue_capacity(&self) -> usize {
        match &self.events.synchronous {
            Some(queue) => queue.capacity(),
            None => self.events.queue.capacity(),
        }
    }
    pub(super) fn check_trigger_player_response(&self, source: &str) -> Result<(), Error> {
        let name = "GetTriggerPlayer";
        if self.inner.program.natives().get(name).is_none()
            && self.inner.program.natives().ambiguous(name).is_none()
        {
            return Ok(());
        }
        Self::contract_in(
            &self.inner,
            name,
            &[],
            "player",
            true,
            Some("player"),
            false,
        )?;
        if self
            .inner
            .program
            .natives()
            .get(name)
            .is_none_or(|n| n.source != source)
        {
            return Err(self.inner.error(name, Failure::Source));
        }
        Ok(())
    }
    pub(super) fn reserve_dialog_event_delivery(
        &mut self,
        count: usize,
        limit: usize,
    ) -> Result<(), Error> {
        let pending = self
            .events
            .queue
            .iter()
            .filter(|event| event.subject.dialog.is_some())
            .count();
        if pending.checked_add(count).is_none_or(|n| n > limit) {
            return Err(self.inner.error(
                "dialog button input",
                Failure::Budget("pending dialog events"),
            ));
        }
        self.events
            .queue
            .try_reserve(count)
            .map_err(|_| self.inner.error("event delivery", Failure::Capacity))
    }

    /// Resolves an event filter the way `queue_event` does, so a caller can check it before a write.
    pub(super) fn resolve_event_filter(
        &self,
        filter: Option<HandleId>,
    ) -> Result<Option<FunctionId>, Error> {
        Ok(match filter {
            None => None,
            Some(id) => Some(match self.inner.entry(id)? {
                Entry::Condition { .. } => self.condition_callback(id)?.function,
                Entry::Filter { .. } => self.filter_callback(id)?.function,
                _ => return Err(self.inner.error("event delivery", Failure::WrongFamily)),
            }),
        })
    }

    /// Pushes an event into capacity that `reserve_event_delivery` already reserved. The push
    /// cannot allocate, so it has no failure path.
    pub(crate) fn push_reserved_event(
        &mut self,
        trigger: HandleId,
        filter: Option<FunctionId>,
        subject: EventSubject,
        event: Option<HandleId>,
    ) {
        let fired = FiredEvent {
            trigger,
            filter,
            subject,
            event,
            region: false,
        };
        match &mut self.events.synchronous {
            Some(queue) => queue.push_back(fired),
            None => self.events.queue.push_back(fired),
        }
    }

    pub(super) fn queue_event(
        &mut self,
        trigger: HandleId,
        filter: Option<HandleId>,
        subject: EventSubject,
        event: Option<HandleId>,
    ) -> Result<(), Error> {
        let filter = match filter {
            None => None,
            Some(id) => Some(match self.inner.entry(id)? {
                Entry::Condition { .. } => self.condition_callback(id)?.function,
                Entry::Filter { .. } => self.filter_callback(id)?.function,
                _ => return Err(self.inner.error("event delivery", Failure::WrongFamily)),
            }),
        };
        self.events
            .queue
            .try_reserve(1)
            .map_err(|_| self.inner.error("event delivery", Failure::Capacity))?;
        self.events.queue.push_back(FiredEvent {
            trigger,
            filter,
            subject,
            event,
            region: false,
        });
        Ok(())
    }

    pub(crate) fn begin_queued_region_filter(
        &mut self,
        fired: FiredEvent,
    ) -> Result<FunctionId, Error> {
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error("region filter", Failure::Budget("nested native callbacks")));
        }
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error("region filter", Failure::Capacity))?;
        let function = fired.filter.expect("queued region predicate");
        self.callbacks
            .push(NativeCallback::Region(Box::new(RegionFilterFrame {
                result: Value::Null,
                events: VecDeque::new(),
                active: Some(fired),
            })));
        Ok(function)
    }

    pub(crate) fn finish_queued_region_filter(&mut self) -> Option<FiredEvent> {
        if !matches!(self.callbacks.last(), Some(NativeCallback::Region(_))) {
            return None;
        }
        let Some(NativeCallback::Region(frame)) = self.callbacks.pop() else {
            unreachable!()
        };
        frame.active
    }

    pub(crate) fn restore_fired_event(&mut self, event: FiredEvent) {
        self.events.queue.push_front(event);
    }

    pub(crate) fn take_region_event(&mut self) -> Option<FiredEvent> {
        if self.events.queue.front().is_some_and(|event| event.region) {
            self.events.queue.pop_front()
        } else {
            None
        }
    }

    pub fn take_fired_event(&mut self) -> Option<FiredEvent> {
        self.events.queue.pop_front()
    }

    /// Install the event context. `None` skips a destroyed or disabled trigger.
    pub fn begin_fired_event(
        &mut self,
        fired: &FiredEvent,
    ) -> Result<Option<TriggerDelivery>, Error> {
        self.begin_fired_event_context(fired, false)
    }

    pub(super) fn begin_player_state_fired_event(
        &mut self,
        fired: &FiredEvent,
    ) -> Result<Option<TriggerDelivery>, Error> {
        self.begin_fired_event_context(fired, true)
    }

    fn begin_fired_event_context(
        &mut self,
        fired: &FiredEvent,
        nested: bool,
    ) -> Result<Option<TriggerDelivery>, Error> {
        let name = "event delivery";
        if fired
            .subject
            .morph
            .is_some_and(|c| !self.morph_context_live(c))
        {
            self.settle_morph_event(fired.subject.morph);
            return Ok(None);
        }
        if !nested
            && (self.events.active
                || self
                    .trigger_runtime
                    .as_ref()
                    .is_some_and(|s| s.active.is_some()))
        {
            return Err(self
                .inner
                .error(name, Failure::TriggerState("unfinished trigger")));
        }
        if matches!(self.inner.entry(fired.trigger)?, Entry::DeadTrigger)
            || self.trigger_enabled(fired.trigger)? == Some(false)
        {
            // No delivery means no finish call, so the powerup settles here.
            self.settle_powerup_item(fired.subject.item);
            self.settle_construction_event(fired.subject.construction);
            self.settle_mirror_event(fired.subject.mirror);
            self.settle_slow_event(fired.subject.slow);
            self.settle_morph_event(fired.subject.morph);
            self.settle_autocast_event(fired.subject.autocast);
            return Ok(None);
        }
        let delivery = self.trigger_delivery(fired.trigger, name)?;
        self.events
            .previous
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        let state = self
            .trigger_runtime
            .as_mut()
            .ok_or_else(|| self.inner.error(name, Failure::TriggerState("no runtime")))?;
        self.events.previous.push(DeliveryContext {
            trigger: state.active,
            event: state.event_context,
            subject: self.events.subject,
            active: self.events.active,
        });
        state.active = Some(fired.trigger);
        state.event_context = fired.event;
        self.events.subject = fired.subject;
        self.events.active = true;
        Ok(Some(delivery))
    }

    pub fn finish_fired_event(&mut self) {
        let previous = self.events.previous.pop();
        if let Some(state) = &mut self.trigger_runtime {
            state.active = previous.as_ref().and_then(|context| context.trigger);
            state.event_context = previous.as_ref().and_then(|context| context.event);
        }
        let item = self.events.subject.item;
        let construction = self.events.subject.construction;
        let mirror = self.events.subject.mirror;
        let slow = self.events.subject.slow;
        let morph = self.events.subject.morph;
        let autocast = self.events.subject.autocast;
        self.events.subject = previous
            .as_ref()
            .map_or_else(EventSubject::default, |context| context.subject);
        self.events.active = previous.is_some_and(|context| context.active);
        self.settle_powerup_item(item);
        self.settle_construction_event(construction);
        self.settle_mirror_event(mirror);
        self.settle_slow_event(slow);
        self.settle_morph_event(morph);
        self.settle_autocast_event(autocast);
    }

    /// Consumes a claimed powerup once no pickup event for that item is still queued.
    pub(crate) fn settle_powerup_item(&mut self, item: Option<HandleId>) {
        let Some(item) = item else { return };
        if self
            .events
            .queue
            .iter()
            .any(|e| e.subject.item == Some(item))
        {
            return;
        }
        // A claimed handle was validated as an item when its grant was staged.
        if let Ok(Entry::Item { record }) = self.inner.entry_mut(item)
            && record.claimed
        {
            record.consumed = true;
        }
    }

    pub(super) fn autocast_event_pending(&self, context: (HandleId, u64)) -> bool {
        self.events
            .queue
            .iter()
            .any(|e| e.subject.autocast == Some(context))
            || self
                .events
                .synchronous
                .as_ref()
                .is_some_and(|q| q.iter().any(|e| e.subject.autocast == Some(context)))
            || self
                .synchronous_frames
                .iter()
                .any(|f| f.events.iter().any(|e| e.subject.autocast == Some(context)))
            || (self.events.active && self.events.subject.autocast == Some(context))
            || self
                .events
                .previous
                .iter()
                .any(|e| e.active && e.subject.autocast == Some(context))
    }
    pub(super) fn morph_event_pending(&self, context: super::unit_morph::Context) -> bool {
        self.events
            .queue
            .iter()
            .any(|e| e.subject.morph == Some(context))
            || self
                .events
                .synchronous
                .as_ref()
                .is_some_and(|q| q.iter().any(|e| e.subject.morph == Some(context)))
            || self
                .synchronous_frames
                .iter()
                .any(|f| f.events.iter().any(|e| e.subject.morph == Some(context)))
            || (self.events.active && self.events.subject.morph == Some(context))
            || self
                .events
                .previous
                .iter()
                .any(|e| e.active && e.subject.morph == Some(context))
    }
    pub(super) fn mirror_event_pending(
        &self,
        context: super::unit_mirror_image::MirrorEventContext,
    ) -> bool {
        self.events
            .queue
            .iter()
            .any(|e| e.subject.mirror == Some(context))
            || self
                .events
                .synchronous
                .as_ref()
                .is_some_and(|q| q.iter().any(|e| e.subject.mirror == Some(context)))
            || self
                .synchronous_frames
                .iter()
                .any(|f| f.events.iter().any(|e| e.subject.mirror == Some(context)))
            || (self.events.active && self.events.subject.mirror == Some(context))
            || self
                .events
                .previous
                .iter()
                .any(|e| e.active && e.subject.mirror == Some(context))
    }
    pub(crate) fn has_queued_mirror_events(&self) -> bool {
        self.events.queue.iter().any(|e| {
            e.subject.mirror.is_some() || e.subject.morph.is_some() || e.subject.slow.is_some()
        })
    }

    pub(super) fn slow_event_pending(&self, context: super::unit_curse::slow::Context) -> bool {
        self.events
            .queue
            .iter()
            .any(|e| e.subject.slow == Some(context))
            || self
                .events
                .synchronous
                .as_ref()
                .is_some_and(|q| q.iter().any(|e| e.subject.slow == Some(context)))
            || self
                .synchronous_frames
                .iter()
                .any(|f| f.events.iter().any(|e| e.subject.slow == Some(context)))
            || (self.events.active && self.events.subject.slow == Some(context))
            || self
                .events
                .previous
                .iter()
                .any(|e| e.active && e.subject.slow == Some(context))
    }

    pub(super) fn construction_event_pending(
        &self,
        context: super::unit_construction::Context,
    ) -> bool {
        self.events
            .queue
            .iter()
            .any(|e| e.subject.construction == Some(context))
            || self
                .events
                .synchronous
                .as_ref()
                .is_some_and(|q| q.iter().any(|e| e.subject.construction == Some(context)))
            || (self.events.active && self.events.subject.construction == Some(context))
            || self
                .events
                .previous
                .iter()
                .any(|e| e.active && e.subject.construction == Some(context))
    }

    pub(super) fn event_response_native(
        &self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if matches!(name, "GetClickedDialog" | "GetClickedButton") && self.dialogs.is_none() {
            return None;
        }
        if !RESPONSES.contains(&name) || !args.is_empty() {
            return None;
        }
        let native = self.inner.program.natives().get(name)?;
        if matches!(name, "GetTriggerWidget" | "GetTriggerDestructable") {
            let source = self
                .triggers
                .as_ref()
                .and_then(|admitted| admitted.death_event_source.as_deref())?;
            self.destructable_death_event_handle()?;
            if native.source != source {
                return Some(Err(self.inner.error(name, Failure::Source)));
            }
        }
        let subject = self.events.subject;
        if name == "GetIssuedOrderId" {
            let result = (|| {
                Self::contract(&self.inner, name, &[], "integer", true, None)?;
                if native.source != self.unit_declaration()?.0 {
                    return Err(self.inner.error(name, Failure::Source));
                }
                Ok(Value::Int(subject.issued_order.unwrap_or(0)))
            })();
            return Some(result);
        }
        if name == "GetResearched" {
            let result = (|| {
                Self::contract(&self.inner, name, &[], "integer", true, None)?;
                if let Ok((source, _)) = self.unit_declaration()
                    && native.source != source
                {
                    return Err(self.inner.error(name, Failure::Source));
                }
                Ok(Value::Int(subject.researched.unwrap_or(0)))
            })();
            return Some(result);
        }
        if name == "GetSpellAbilityId" {
            return Some(Ok(Value::Int(subject.spell_ability.unwrap_or(0))));
        }
        if name == "GetEventDamage" {
            return Some((|| {
                Self::contract(&self.inner, name, &[], "real", true, None)?;
                Ok(Value::Real(subject.damage_bits.map_or(0.0, f32::from_bits)))
            })());
        }
        if name == "GetSaveBasicFilename" {
            return Some((|| {
                Self::contract(&self.inner, name, &[], "string", true, None)?;
                Ok(self
                    .events
                    .save_basic_filename
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map_or(Value::Null, |s| Value::Str(s.into())))
            })());
        }
        if matches!(
            name,
            "GetConstructingStructure" | "GetConstructedStructure" | "GetCancelledStructure"
        ) {
            let result = (|| {
                Self::contract(&self.inner, name, &[], "unit", true, None)?;
                if native.source != self.unit_declaration()?.0 {
                    return Err(self.inner.error(name, Failure::Source));
                }
                let phase = match name {
                    "GetConstructingStructure" => super::unit_construction::Phase::Start,
                    "GetConstructedStructure" => super::unit_construction::Phase::Finish,
                    _ => super::unit_construction::Phase::Cancel,
                };
                Ok(subject
                    .construction
                    .filter(|c| c.phase == phase)
                    .map_or(Value::Null, |c| Value::Handle(c.site)))
            })();
            return Some(result);
        }
        if matches!(name, "GetTrainedUnit" | "GetTrainedUnitType") {
            let result = if name == "GetTrainedUnit" {
                "unit"
            } else {
                "integer"
            };
            if let Err(error) = Self::contract(&self.inner, name, &[], result, true, None) {
                return Some(Err(error));
            }
            let source = self.unit_declaration().ok()?.0;
            if native.source != source {
                return Some(Err(self.inner.error(name, Failure::Source)));
            }
            if name == "GetTrainedUnitType" {
                return Some(Ok(Value::Int(subject.trained_type.unwrap_or(0))));
            }
        }
        if matches!(
            name,
            "GetLevelingUnit" | "GetLearningUnit" | "GetLearnedSkill" | "GetLearnedSkillLevel"
        ) && !self.has_hero_skills()
        {
            return None;
        }
        if matches!(name, "GetLearnedSkill" | "GetLearnedSkillLevel") {
            return Some(Ok(Value::Int(match subject.hero {
                Some(HeroEvent::Skill { ability, level }) => {
                    if name == "GetLearnedSkill" {
                        ability
                    } else {
                        level
                    }
                }
                _ => 0,
            })));
        }
        if name == "GetTriggerPlayer" {
            let source = &self.inner.program.natives().get("CreateTimer")?.source;
            if let Err(error) = self.check_trigger_player_response(source) {
                return Some(Err(error));
            }
            if self.events.active && subject.player.is_none() {
                return None;
            }
        }
        if matches!(
            name,
            "GetBuyingUnit"
                | "GetOrderedUnit"
                | "GetChangingUnit"
                | "GetChangingUnitPrevOwner"
                | "GetRevivingUnit"
                | "GetSoldUnit"
        ) {
            let result_ty = if name == "GetChangingUnitPrevOwner" {
                "player"
            } else {
                "unit"
            };
            if let Err(error) = Self::contract(&self.inner, name, &[], result_ty, true, None) {
                return Some(Err(error));
            }
            if let Ok((source, _)) = self.unit_declaration()
                && native.source != source
            {
                return Some(Err(self.inner.error(name, Failure::Source)));
            }
        }
        let value = match name {
            "GetOrderedUnit" => subject
                .issued_order
                .is_some()
                .then_some(subject.unit)
                .flatten(),
            "GetChangingUnit" => subject
                .prev_owner
                .is_some()
                .then_some(subject.unit)
                .flatten(),
            "GetChangingUnitPrevOwner" => subject.prev_owner,
            "GetBuyingUnit" => subject.buyer,
            "GetRevivingUnit" => subject.reviving,
            "GetSoldUnit" => subject.sold_unit,
            "GetTrainedUnit" => subject.trained,
            "GetLevelingUnit" => matches!(subject.hero, Some(HeroEvent::Level))
                .then_some(subject.unit)
                .flatten(),
            "GetLearningUnit" => matches!(subject.hero, Some(HeroEvent::Skill { .. }))
                .then_some(subject.unit)
                .flatten(),
            "GetKillingUnit" | "GetAttacker" => subject.source,
            "GetManipulatedItem" => subject.item,
            "GetSellingUnit" => subject.sale.map(|sale| sale.shop),
            "GetSoldItem" => subject.sale.map(|sale| sale.item),
            "GetSummoningUnit" => subject.summon.map(|summon| summon.summoner),
            "GetSummonedUnit" => subject.summon.map(|summon| summon.summoned),
            "GetManipulatingUnit" => subject.unit,
            "GetClickedDialog" => subject.dialog,
            "GetClickedButton" => subject.button,
            "GetTriggerPlayer" => subject.player,
            "GetEventPlayerState" => subject.player_state,
            "GetEventUnitState" => subject.unit_state,
            "GetTriggerWidget" => subject.unit.or(subject.destructable),
            "GetTriggerDestructable" => subject.destructable,
            "GetSpellTargetUnit" => subject.spell_target,
            _ if subject.unit.is_some() => subject.unit,
            // Fall through to range delivery, which owns its own responses.
            "GetTriggerUnit" | "GetEnteringUnit" if self.range_context().is_some() => return None,
            _ => None,
        };
        Some(Ok(value.map_or(Value::Null, Value::Handle)))
    }

    #[cfg(test)]
    pub(crate) fn set_event_subject_for_test(&mut self, subject: EventSubject) {
        self.events.subject = subject;
    }

    pub(crate) fn has_region_subscriptions(&self) -> bool {
        !self.inner.region_event_slots.is_empty()
    }

    pub(super) fn region_unit_mutator(name: &str) -> bool {
        matches!(
            name,
            "CreateUnit"
                | "CreateUnitAtLoc"
                | "CreateCorpse"
                | "CreateBlightedGoldmine"
                | "SetUnitPosition"
                | "SetUnitPositionLoc"
                | "ShowUnit"
                | "ReviveHero"
                | "ReviveHeroLoc"
        )
    }

    /// Owned-VM mutations run filters before returning, without installing the
    /// later condition/action thread's event context.
    pub(super) fn begin_region_unit_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, String> {
        if !Self::region_unit_mutator(name) || !self.has_region_subscriptions() {
            return Ok(None);
        }
        if self.callbacks.len() >= pcx_script::eval::MAX_CALL_DEPTH as usize {
            return Err(self
                .inner
                .error(name, Failure::Budget("nested native callbacks"))
                .to_string());
        }
        self.callbacks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity).to_string())?;
        self.events.region_mutation = Some(VecDeque::new());
        let result = pcx_script::Host::native(self, name, args);
        let events = self
            .events
            .region_mutation
            .take()
            .expect("region mutation batch");
        let result = result?;
        if events.is_empty() {
            return Ok(Some(ScriptCall::Return(result)));
        }
        self.callbacks
            .push(NativeCallback::Region(Box::new(RegionFilterFrame {
                result,
                events,
                active: None,
            })));
        self.next_region_filter()
            .map(Some)
            .map_err(|e| e.to_string())
    }

    fn next_region_filter(&mut self) -> Result<ScriptCall, Error> {
        loop {
            let Some(NativeCallback::Region(frame)) = self.callbacks.last_mut() else {
                return Err(self.inner.error("region filter", Failure::Identity));
            };
            let Some(event) = frame.events.pop_front() else {
                let Some(NativeCallback::Region(frame)) = self.callbacks.pop() else {
                    unreachable!()
                };
                return Ok(ScriptCall::Return(frame.result));
            };
            if let Some(function) = event.filter {
                frame.active = Some(event);
                return Ok(ScriptCall::Call(function));
            }
            self.events.queue.push_back(event);
        }
    }

    pub(super) fn continue_region_filter(&mut self, value: Value) -> Result<ScriptCall, Error> {
        let Value::Bool(accepted) = value else {
            return Err(self.inner.error(
                "region filter",
                Failure::RegionState("filter did not return boolean"),
            ));
        };
        let Some(NativeCallback::Region(frame)) = self.callbacks.last_mut() else {
            return Err(self.inner.error("region filter", Failure::Identity));
        };
        let mut event = frame.active.take().expect("active region filter");
        if accepted {
            event.filter = None;
            self.events.queue.push_back(event);
        }
        self.next_region_filter()
    }

    pub(super) fn current_region_units(&self, region: HandleId) -> Result<Vec<HandleId>, Error> {
        let mut members = Vec::new();
        for (unit, record) in self.executed_units() {
            if let Some(point) = record.position
                && self.region_contains_point(region, point, "region registration")?
            {
                members.push(unit);
            }
        }
        Ok(members)
    }

    pub(super) fn seed_region_event(&mut self, event: HandleId, units: Vec<HandleId>) {
        self.events.region_members.retain(|(id, _)| *id != event);
        self.events
            .region_members
            .extend(units.into_iter().map(|unit| (event, unit)));
    }

    pub(super) fn observe_region_mutation(
        &mut self,
        name: &str,
        args: &[Value],
        result: &Value,
    ) -> Result<(), Error> {
        if !self.has_region_subscriptions() {
            return Ok(());
        }
        if name == "RemoveUnit" {
            if let Some(Value::Handle(unit)) = args.first() {
                self.events.region_interpolated.remove(unit);
            }
            return Ok(());
        }
        if matches!(
            name,
            "RegionAddRect"
                | "RegionClearRect"
                | "RegionAddCell"
                | "RegionAddCellAtLoc"
                | "RegionClearCell"
                | "RegionClearCellAtLoc"
        ) {
            if let Some(Value::Handle(region)) = args.first() {
                let events: Vec<_> = self
                    .inner
                    .region_event_slots
                    .iter()
                    .filter_map(|&slot| {
                        if let Entry::RegisteredRegionEvent(record) = &self.inner.arena[slot]
                            && record.region == *region
                        {
                            Some(self.inner.id(slot, name).map(|id| (id, record.region)))
                        } else {
                            None
                        }
                    })
                    .collect::<Result<_, _>>()?;
                for (event, region) in events {
                    let units = self.current_region_units(region)?;
                    self.seed_region_event(event, units);
                }
            }
            return Ok(());
        }
        if !Self::region_unit_mutator(name) {
            return Ok(());
        }
        let unit = if matches!(
            name,
            "CreateUnit" | "CreateUnitAtLoc" | "CreateCorpse" | "CreateBlightedGoldmine"
        ) {
            result
        } else {
            args.first().unwrap_or(&Value::Null)
        };
        let Value::Handle(unit) = unit else {
            return Ok(());
        };
        let Entry::Unit { record } = self.inner.entry(*unit)? else {
            return Ok(());
        };
        let Some(point) = record.position else {
            return Ok(());
        };
        self.capture_region_position(*unit, point, name, None)
    }

    pub(super) fn capture_region_motion(
        &mut self,
        unit: HandleId,
        from: [f32; 2],
        to: [f32; 2],
        work: &mut usize,
    ) -> Result<(), Error> {
        if from == to || !self.has_region_subscriptions() {
            return Ok(());
        }
        if self.region_motion_is_interpolated() {
            self.events.region_interpolated.insert(unit);
            return Ok(());
        }
        self.capture_region_position(unit, to, "region motion", Some(work))
    }

    pub(super) fn flush_region_motion_positions(&mut self, work: &mut usize) -> Result<(), Error> {
        let units: Vec<_> = self.events.region_interpolated.iter().copied().collect();
        for unit in units {
            *work = work.checked_sub(1).ok_or_else(|| {
                self.inner
                    .error("region motion", Failure::Budget("pending region positions"))
            })?;
            let point = match self.inner.entry(unit)? {
                Entry::Unit { record } => record.position,
                _ => None,
            };
            if let Some(point) = point {
                self.capture_region_position(unit, point, "region motion", Some(work))?;
            } else {
                self.events.region_interpolated.remove(&unit);
            }
        }
        Ok(())
    }

    fn capture_region_position(
        &mut self,
        unit: HandleId,
        point: [f32; 2],
        name: &str,
        mut work: Option<&mut usize>,
    ) -> Result<(), Error> {
        self.events.region_interpolated.remove(&unit);
        let mut changed = Vec::new();
        for &slot in &self.inner.region_event_slots {
            if let Some(work) = work.as_deref_mut() {
                *work = work.checked_sub(1).ok_or_else(|| {
                    self.inner
                        .error(name, Failure::Budget("region motion scan"))
                })?;
            }
            let Entry::RegisteredRegionEvent(record) = &self.inner.arena[slot] else {
                continue;
            };
            if matches!(self.inner.entry(record.trigger)?, Entry::DeadTrigger)
                || matches!(
                    self.inner.entry(record.region)?,
                    Entry::RemovedRegion { .. }
                )
            {
                continue;
            }
            let event = self.inner.id(slot, name)?;
            let before = self.events.region_members.contains(&(event, unit));
            let inside = self.region_contains_point(record.region, point, name)?;
            changed.push((event, *record, before, inside));
        }
        let count = changed
            .iter()
            .filter(|(_, record, before, inside)| {
                before != inside && (*inside == (record.kind == super::RegionEventKind::Enter))
            })
            .count();
        self.reserve_game_event_delivery(count)?;
        self.events
            .queue
            .try_reserve(self.pending_region_filters() + count)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        if let Some(events) = &mut self.events.region_mutation {
            events
                .try_reserve(count)
                .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        }
        for (id, record, before, inside) in changed {
            if inside {
                self.events.region_members.insert((id, unit));
            } else {
                self.events.region_members.remove(&(id, unit));
            }
            if before == inside || inside != (record.kind == super::RegionEventKind::Enter) {
                continue;
            }
            self.queue_event(
                record.trigger,
                record.filter,
                EventSubject {
                    unit: Some(unit),
                    ..EventSubject::default()
                },
                self.region_event_id(record.kind),
            )?;
            self.events
                .queue
                .back_mut()
                .expect("captured region event")
                .region = true;
            if let Some(events) = &mut self.events.region_mutation {
                events.push_back(self.events.queue.pop_back().expect("captured region event"));
            }
        }
        Ok(())
    }

    /// Sample fallback crossings from current membership of retained units in
    /// each registered region, using the same selected cell or fallback predicate
    /// as point and location queries.
    pub fn poll_region_events(&mut self, work: &mut usize) -> Result<usize, Error> {
        let name = "region delivery";
        if self.regions.is_none() || self.trigger_runtime.is_none() {
            return Ok(0);
        }
        let mut registrations = Vec::new();
        for &index in &self.inner.region_event_slots {
            if let Entry::RegisteredRegionEvent(record) = &self.inner.arena[index]
                && !matches!(self.inner.entry(record.trigger)?, Entry::DeadTrigger)
                && !matches!(
                    self.inner.entry(record.region)?,
                    Entry::RemovedRegion { .. }
                )
            {
                let id = self.inner.id(index, name)?;
                registrations.push((id, *record));
            }
        }
        if registrations.is_empty() {
            return Ok(0);
        }
        let mut units = Vec::new();
        for (id, unit) in self.executed_units() {
            if let Some(position) = unit.position {
                units.push((id, position));
            }
        }
        let mut members = BTreeSet::new();
        let mut fired = Vec::new();
        for (event, record) in &registrations {
            for &(unit, [x, y]) in &units {
                *work = work
                    .checked_sub(1)
                    .ok_or_else(|| self.inner.error(name, Failure::Budget("region scan")))?;
                if self.events.region_interpolated.contains(&unit) {
                    if self.events.region_members.contains(&(*event, unit)) {
                        members.insert((*event, unit));
                    }
                    continue;
                }
                let inside = self.region_contains_point(record.region, [x, y], name)?;
                if inside {
                    members.insert((*event, unit));
                }
            }
        }
        for (event, record) in &registrations {
            // shortcut: changes outside script mutators and activity movement
            // still rely on boundary sampling.
            let changed: Vec<HandleId> = match record.kind {
                super::RegionEventKind::Enter => members
                    .iter()
                    .filter(|m| m.0 == *event && !self.events.region_members.contains(m))
                    .map(|m| m.1)
                    .collect(),
                super::RegionEventKind::Leave => self
                    .events
                    .region_members
                    .iter()
                    .filter(|m| {
                        m.0 == *event
                            && !members.contains(m)
                            && matches!(self.inner.entry(m.1), Ok(Entry::Unit { .. }))
                    })
                    .map(|m| m.1)
                    .collect(),
            };
            for unit in changed {
                fired.push((
                    record.trigger,
                    record.filter,
                    unit,
                    self.region_event_id(record.kind),
                ));
            }
        }
        self.events.region_members = members;
        let count = fired.len();
        for (trigger, filter, unit, event) in fired {
            let subject = EventSubject {
                unit: Some(unit),
                ..EventSubject::default()
            };
            self.queue_event(trigger, filter, subject, event)?;
            self.events
                .queue
                .back_mut()
                .expect("polled region event")
                .region = true;
        }
        Ok(count)
    }
}
