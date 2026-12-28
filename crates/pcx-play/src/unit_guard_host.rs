//! Managed AI guard membership and source-distance/time home returns.
use super::{Combat, Entry, Error, Failure, ObjectHost};
use crate::unit_guard_rules::Rules;
use pcx_objects::editor::misc::CombatRules;
use pcx_script::{HandleId, Value};
use pcx_sim::world::Definition;
const REMOVE: &str = "RemoveGuardPosition";
const REMOVE_ALL: &str = "RemoveAllGuardPositions";
const RECYCLE: &str = "RecycleGuardPosition";
#[derive(Clone, Copy, Debug)]
pub struct GuardBudget {
    pub max_units: usize,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitGuard {
    pub owner: HandleId,
    pub home: [f32; 2],
    pub released: bool,
    pub returning: bool,
    beyond: bool,
    chase_since: Option<f64>,
    observed_through: f64,
    settled_at: Option<[f32; 2]>,
    explicit_move: bool,
}
#[derive(Clone, Copy)]
struct ReturnRules {
    distance: f32,
    maximum: Option<f32>,
    timeout: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Continue,
    Return,
    Wait,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct GuardCombatStep {
    pub skip_acquisition: bool,
    pub motion_replaced: bool,
}
pub struct GuardState {
    native: Rules,
    source: CombatRules,
    budget: GuardBudget,
    computer: i32,
    records: Vec<(HandleId, UnitGuard)>,
}
impl GuardState {
    pub(super) fn capacity(&self) -> usize {
        self.budget.max_units
    }
    pub fn get(&self, unit: HandleId) -> Option<&UnitGuard> {
        self.records
            .iter()
            .find(|(id, _)| *id == unit)
            .map(|(_, g)| g)
    }
    pub fn records(&self) -> &[(HandleId, UnitGuard)] {
        &self.records
    }
    pub fn native_rules(&self) -> &Rules {
        &self.native
    }
    pub fn source_rules(&self) -> &CombatRules {
        &self.source
    }
}
fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
impl UnitGuard {
    fn new(owner: HandleId, home: [f32; 2], now: f64) -> Self {
        Self {
            owner,
            home,
            released: false,
            returning: false,
            beyond: false,
            chase_since: None,
            observed_through: now,
            settled_at: None,
            explicit_move: false,
        }
    }
    fn plan(
        &mut self,
        position: [f32; 2],
        now: f64,
        chasing: bool,
        moving: bool,
        tolerance: f32,
        rules: ReturnRules,
    ) -> Result<Decision, &'static str> {
        if !now.is_finite()
            || now < self.observed_through
            || !position.iter().all(|v| v.is_finite())
            || !tolerance.is_finite()
            || tolerance < 0.
        {
            return Err("invalid guard position/clock/arrival extent");
        }
        self.observed_through = now;
        if self.released {
            return Ok(Decision::Continue);
        }
        let from_home = distance(position, self.home);
        if self.returning {
            if from_home <= tolerance || !moving {
                self.returning = false;
                self.beyond = false;
                self.chase_since = None;
                self.settled_at = Some(position);
                return Ok(Decision::Continue);
            }
            return Ok(Decision::Wait);
        }
        if self.settled_at == Some(position) && !chasing {
            return Ok(Decision::Continue);
        }
        self.settled_at = None;
        if from_home > rules.distance {
            self.beyond = true;
        }
        if !self.beyond {
            return Ok(Decision::Continue);
        }
        if chasing {
            if !rules.maximum.is_some_and(|maximum| from_home > maximum) {
                let since = *self.chase_since.get_or_insert(now);
                if now - since < rules.timeout {
                    return Ok(Decision::Continue);
                }
            }
        } else if moving {
            // A live explicit point order is not an idle AI return request.
            return Ok(Decision::Continue);
        }
        self.returning = true;
        self.chase_since = None;
        Ok(Decision::Return)
    }
    fn attacked(&mut self, now: f64) {
        if self.beyond {
            self.chase_since = Some(now);
        }
        self.settled_at = None;
    }
    fn resumed(&mut self, since: f64, now: f64) {
        if let Some(chase) = &mut self.chase_since {
            *chase += now - since.max(*chase);
        }
        self.observed_through = now;
    }
    fn ordered(&mut self) {
        self.returning = false;
        self.beyond = false;
        self.chase_since = None;
        self.settled_at = None;
        self.explicit_move = false;
    }
}
/// Current recreation eligibility: normal mobile armed units participate in
/// their computer owner's guard AI. Native special type-mask mapping is open.
pub(super) fn candidate(definition: &Definition, combat: Option<&Combat>) -> Result<bool, String> {
    if !combat.is_some_and(|c| !c.dead && c.weapon.is_some()) {
        return Ok(false);
    }
    let movement =
        super::unit_positions::text(definition, pcx_objects::editor::SlkId::UnitData, "movetp")
            .map_err(str::to_owned)?;
    match movement {
        "foot" | "horse" | "hover" | "fly" | "float" | "amph" => Ok(true),
        "" | "_" | "none" => Ok(false),
        _ => Err("guard movement class is not admitted".into()),
    }
}
impl ObjectHost {
    pub fn with_unit_guards(
        mut self,
        native: Rules,
        source: CombatRules,
        budget: GuardBudget,
    ) -> Result<Self, Error> {
        let fail = |detail: &str| {
            self.inner
                .error(REMOVE, Failure::UnitActivity(detail.into()))
        };
        if self.guards.is_some()
            || self.combat.is_none()
            || self.unit_activity.is_none()
            || self.executed_units().next().is_some()
        {
            return Err(fail(
                "guard admission requires combat/activity before units, once",
            ));
        }
        if self.inner.program.natives().get(REMOVE).is_none()
            && self.inner.program.natives().ambiguous(REMOVE).is_none()
        {
            return Ok(self);
        }
        Self::contract(
            &self.inner,
            REMOVE,
            &["unit"],
            "nothing",
            false,
            Some("unit"),
        )?;
        let declared = &self
            .inner
            .program
            .natives()
            .get(REMOVE)
            .expect("checked guard declaration")
            .source;
        for n in ["CreateUnit", "Player", "GetPlayerController"] {
            if self
                .inner
                .program
                .natives()
                .get(n)
                .is_none_or(|n| &n.source != declared)
            {
                return Err(self.inner.error(REMOVE, Failure::Source));
            }
        }
        let registry = self
            .order_registry
            .as_ref()
            .ok_or_else(|| fail("guard order registry is not admitted"))?;
        if registry.binding().image_sha256 != native.image_sha256
            || self.activity_stop_order() != Some(native.stop_order())
        {
            return Err(fail(
                "guard release order differs from selected order registry",
            ));
        }
        if source.sources.is_empty()
            || [
                source.guard_distance,
                source.max_guard_distance,
                source.guard_return_time,
            ]
            .iter()
            .any(|v| !v.is_finite() || *v < 0.)
            || source.max_guard_distance < source.guard_distance
        {
            return Err(fail("invalid source guard distance/time relationships"));
        }
        std::alloc::Layout::array::<(HandleId, UnitGuard)>(budget.max_units)
            .map_err(|_| self.inner.error(REMOVE, Failure::Capacity))?;
        let computer = self.source_enumerand(REMOVE, "MAP_CONTROL_COMPUTER", "mapcontrol")?;
        self.guards = Some(GuardState {
            native,
            source,
            budget,
            computer,
            records: Vec::new(),
        });
        Ok(self)
    }
    pub fn guard_state(&self) -> Option<&GuardState> {
        self.guards.as_ref()
    }
    /// Check the admitted controller before inspecting guard-specific unit fields.
    pub(super) fn guard_managed_owner(&mut self, owner: HandleId) -> Result<bool, Error> {
        let Some(computer) = self.guards.as_ref().map(|state| state.computer) else {
            return Ok(false);
        };
        let controller = self
            .player_native("GetPlayerController", &[Value::Handle(owner)])
            .ok_or_else(|| {
                self.inner.error(
                    REMOVE,
                    Failure::PlayerState("guard controller view is not admitted"),
                )
            })??;
        let Value::Handle(controller) = controller else {
            return Err(self.inner.error(REMOVE, Failure::Signature));
        };
        Ok(self.inner.symbolic_value(controller, "mapcontrol")? == computer)
    }
    /// Preflight before the unit/owner publication; publish immediately afterward.
    pub(super) fn prepare_unit_guard(
        &mut self,
        prior: Option<HandleId>,
        owner: HandleId,
        position: [f32; 2],
        eligible: bool,
    ) -> Result<Option<UnitGuard>, Error> {
        if !eligible || !self.guard_managed_owner(owner)? {
            return Ok(None);
        }
        if !position.iter().all(|v| v.is_finite()) {
            return Err(self.inner.error(
                REMOVE,
                Failure::UnitActivity("finite guard home required".into()),
            ));
        }
        let now = self.timer_game_time().ok_or_else(|| {
            self.inner.error(
                REMOVE,
                Failure::UnitActivity("guard clock is not admitted".into()),
            )
        })?;
        if !now.is_finite() || now < 0. {
            return Err(self.inner.error(
                REMOVE,
                Failure::UnitActivity("finite nonnegative guard clock required".into()),
            ));
        }
        let state = self.guards.as_mut().expect("admitted guards");
        let replacing = prior.is_some_and(|id| state.get(id).is_some());
        if !replacing {
            if state.records.len() >= state.budget.max_units {
                return Err(self
                    .inner
                    .error(REMOVE, Failure::Budget("managed unit guards")));
            }
            state
                .records
                .try_reserve(1)
                .map_err(|_| self.inner.error(REMOVE, Failure::Capacity))?;
        }
        Ok(Some(UnitGuard::new(owner, position, now)))
    }
    pub(super) fn publish_unit_guard(&mut self, unit: HandleId, guard: Option<UnitGuard>) {
        let Some(state) = &mut self.guards else {
            return;
        };
        if let Some(at) = state.records.iter().position(|(id, _)| *id == unit) {
            if let Some(guard) = guard {
                state.records[at].1 = guard;
            } else {
                state.records.remove(at);
            }
        } else if let Some(guard) = guard {
            // prepare_unit_guard reserved the slot before creation/transfer.
            state.records.push((unit, guard));
        }
    }

    pub(super) fn prepare_captain_guard(
        &self,
        unit: HandleId,
        owner: HandleId,
        home: [f32; 2],
        name: &str,
    ) -> Result<UnitGuard, Error> {
        let guard = self
            .guard_state()
            .and_then(|state| state.get(unit))
            .ok_or_else(|| {
                self.inner.error(
                    name,
                    Failure::UnitActivity("captain unit guard is not admitted".into()),
                )
            })?;
        let now = self.timer_game_time().ok_or_else(|| {
            self.inner.error(
                name,
                Failure::UnitActivity("guard clock is not admitted".into()),
            )
        })?;
        if guard.owner != owner
            || guard.released
            || !home.iter().all(|v| v.is_finite())
            || !now.is_finite()
            || now < 0.
        {
            return Err(self.inner.error(
                name,
                Failure::UnitActivity("captain guard state is unqualified".into()),
            ));
        }
        Ok(UnitGuard::new(owner, home, now))
    }
    pub(super) fn forget_unit_guard(&mut self, unit: HandleId) {
        if let Some(state) = &mut self.guards {
            state.records.retain(|(id, _)| *id != unit);
        }
    }
    pub(super) fn unit_ordered(&mut self, unit: HandleId) {
        self.morph_ordered(unit);
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit)
            && let Some(abilities) = &mut record.abilities
        {
            abilities.clear_autocast_order();
        }
        self.cancel_mirror_cast(unit);
        self.campaign_ai.clear_captain_route(unit);
        self.forget_campaign_flee(unit);
        self.cancel_harvest(unit);
        self.cancel_unit_follow(unit);
        self.cancel_summon_cast(unit);
        self.forget_curse_cast(unit);
        self.cancel_patrol(unit);
        self.wake_natural_sleep(unit);
        if let Some(state) = &mut self.guards
            && let Some((_, g)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            g.ordered();
        }
    }

    pub(super) fn set_explicit_guard_move(&mut self, unit: HandleId, active: bool) {
        if let Some(state) = &mut self.guards
            && let Some((_, guard)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            guard.explicit_move = active;
        }
    }
    #[cfg(test)]
    pub(crate) fn test_set_guard_returning(&mut self, unit: HandleId, returning: bool) {
        if let Some(state) = &mut self.guards
            && let Some((_, guard)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            guard.returning = returning;
        }
    }
    #[cfg(test)]
    pub(crate) fn test_forget_unit_guard(&mut self, unit: HandleId) {
        self.forget_unit_guard(unit);
    }
    pub(super) fn guard_attacked(&mut self, unit: HandleId, now: f64) {
        if let Some(state) = &mut self.guards
            && let Some((_, g)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            g.attacked(now);
        }
    }
    pub(super) fn guard_resumed(&mut self, unit: HandleId, since: f64, now: f64) {
        if let Some(state) = &mut self.guards
            && let Some((_, guard)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            guard.resumed(since, now);
        }
    }
    pub(super) fn preflight_guard_refresh(
        &mut self,
        unit: HandleId,
        now: f64,
        name: &str,
    ) -> Result<(), Error> {
        let state = self.guards.as_ref().ok_or_else(|| {
            self.inner.error(
                name,
                Failure::UnitActivity("unit guards are not admitted".into()),
            )
        })?;
        let mut guard = state.get(unit).copied().ok_or_else(|| {
            self.inner.error(
                name,
                Failure::UnitActivity("unit guard is not admitted".into()),
            )
        })?;
        let record = self.executed_unit(unit)?;
        if !self.combat_step_eligible(unit, record) {
            return Err(self.inner.error(
                name,
                Failure::UnitActivity("unit cannot receive a guard combat step".into()),
            ));
        }
        let position = record.position.ok_or_else(|| {
            self.inner.error(
                name,
                Failure::UnitActivity("accepted guard position required".into()),
            )
        })?;
        let tolerance = self.unit_collision_radius(unit, name)?;
        let maximum = self
            .creep_owner(guard.owner, name)?
            .then_some(state.source.max_guard_distance);
        let decision = guard
            .plan(
                position,
                now,
                false,
                false,
                tolerance,
                ReturnRules {
                    distance: state.source.guard_distance,
                    maximum,
                    timeout: f64::from(state.source.guard_return_time),
                },
            )
            .map_err(|e| self.inner.error(name, Failure::UnitActivity(e.into())))?;
        if decision == Decision::Return {
            self.prepare_steer_unit_in_range(unit, Some(guard.home), 0., name)?
                .ok_or_else(|| {
                    self.inner.error(
                        name,
                        Failure::UnitActivity("guard cannot return home".into()),
                    )
                })?;
            self.reserve_steer_commits(2, name)?;
        }
        Ok(())
    }
    fn guard_acquisition_plan(
        &self,
        unit: HandleId,
        now: f64,
        chasing: bool,
    ) -> Result<Option<(UnitGuard, Decision)>, Error> {
        let Some(state) = &self.guards else {
            return Ok(None);
        };
        let Some(mut guard) = state.get(unit).copied() else {
            return Ok(None);
        };
        if self.captain_route_owned(unit)
            || self.captain_assault_owned(unit)
            || self.captain_home_pending(unit)
        {
            return Ok(None);
        }
        let record = self.executed_unit(unit)?;
        if !record.shown || record.combat.as_ref().is_none_or(|c| c.dead) {
            return Ok(None);
        }
        let position = record.position.ok_or_else(|| {
            self.inner.error(
                REMOVE,
                Failure::UnitActivity("accepted guard position required".into()),
            )
        })?;
        let moving = record
            .activity
            .as_ref()
            .is_some_and(|a| a.moving() || (a.patrolling() || a.following()) && !guard.returning);
        if record.activity.as_ref().is_some_and(|a| a.held()) {
            return Ok(None);
        }
        // An explicit move settles at its accepted endpoint; an attack-point leg can return to its post.
        if guard.explicit_move && !moving && !chasing {
            guard.explicit_move = false;
            guard.beyond = false;
            guard.chase_since = None;
            guard.settled_at = Some(position);
        }
        let tolerance = self.unit_collision_radius(unit, REMOVE)?;
        let maximum = self
            .creep_owner(guard.owner, REMOVE)?
            .then_some(state.source.max_guard_distance);
        let decision = guard
            .plan(
                position,
                now,
                chasing,
                moving,
                tolerance,
                ReturnRules {
                    distance: state.source.guard_distance,
                    maximum,
                    timeout: f64::from(state.source.guard_return_time),
                },
            )
            .map_err(|e| self.inner.error(REMOVE, Failure::UnitActivity(e.into())))?;
        Ok(Some((guard, decision)))
    }

    /// A skipped acquisition may be a wait that leaves the accepted retreat
    /// route in place, so callers only clear flee ownership when motion was
    /// actually replaced by the guard return.
    #[cfg_attr(
        feature = "profile-cpu",
        tracing::instrument(skip_all, target = "pcx_cpu", name = "combat.guard")
    )]
    pub(super) fn guard_combat_step(
        &mut self,
        unit: HandleId,
        now: f64,
        chasing: bool,
    ) -> Result<GuardCombatStep, Error> {
        let Some((guard, decision)) = self.guard_acquisition_plan(unit, now, chasing)? else {
            return Ok(GuardCombatStep::default());
        };
        let mut motion_replaced = false;
        if decision == Decision::Return {
            if !self.steer_canceling_static_heading(unit, Some(guard.home), REMOVE)? {
                return Ok(GuardCombatStep::default());
            }
            motion_replaced = true;
            self.clear_combat_target(unit);
        }
        if let Some(state) = &mut self.guards
            && let Some((_, g)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            *g = guard;
        }
        Ok(GuardCombatStep {
            skip_acquisition: decision != Decision::Continue,
            motion_replaced,
        })
    }
    pub(super) fn guard_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if name != REMOVE && name != REMOVE_ALL && name != RECYCLE {
            return None;
        }
        self.guards.as_ref()?;
        if name == RECYCLE && self.inner.program.natives().get(RECYCLE).is_none() {
            return None;
        }
        Some((|| {
            if name == REMOVE_ALL {
                return self.remove_all_guard_positions(args);
            }
            if name == RECYCLE {
                self.check_recycle_declaration()?;
            }
            let unit = match args {
                [Value::Null] => return Ok(Value::Null),
                [Value::Handle(id)] => *id,
                _ => return Err(self.inner.error(name, Failure::Signature)),
            };
            match self.inner.entry(unit)? {
                Entry::RemovedUnit { .. } => return Ok(Value::Null),
                Entry::Unit { .. } => {}
                _ => return Err(self.inner.error(name, Failure::WrongFamily)),
            }
            if name == RECYCLE {
                self.recycle_guard_position(unit)?;
            } else {
                self.release_guard_position(unit, name)?;
            }
            Ok(Value::Null)
        })())
    }

    fn check_recycle_declaration(&self) -> Result<(), Error> {
        Self::contract(
            &self.inner,
            RECYCLE,
            &["unit"],
            "nothing",
            false,
            Some("unit"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(RECYCLE).map(|n| &n.source) != natives.get(REMOVE).map(|n| &n.source) {
            return Err(self.inner.error(RECYCLE, Failure::Source));
        }
        Ok(())
    }

    /// `RecycleGuardPosition` (`0x4a4e30`) runs three steps on the unit object:
    /// the `RemoveGuardPosition` removal (`0xab6a50`), a flag write on the unit's
    /// ability list (`0x68e1a0`, argument 0), then the registration used at creation
    /// and owner transfer (`0xab4550`). The removal stops the unit. Registration
    /// re-enrolls an eligible computer unit at its current position with a fresh
    /// chase state, and makes it the newest registration of its owner. The ability
    /// list flag has no state in the recreation.
    fn recycle_guard_position(&mut self, unit: HandleId) -> Result<(), Error> {
        self.release_guard_position(unit, RECYCLE)?;
        let owner = self.executed_unit(unit)?.owner;
        let guard = if self.guard_managed_owner(owner)? {
            let record = self.executed_unit(unit)?;
            let eligible = candidate(&record.definition, record.combat.as_ref())
                .map_err(|error| self.inner.error(RECYCLE, Failure::UnitActivity(error)))?;
            if eligible {
                let position = record.position.ok_or_else(|| {
                    self.inner.error(
                        RECYCLE,
                        Failure::UnitActivity("guard recycle requires accepted placement".into()),
                    )
                })?;
                self.prepare_unit_guard(Some(unit), owner, position, true)?
            } else {
                None
            }
        } else {
            None
        };
        self.record_town_registration(unit);
        self.publish_unit_guard(unit, guard);
        Ok(())
    }

    /// `RemoveAllGuardPositions(player)`: the single-unit release for every unit the managed
    /// guard list holds for that owner. A recreation reading of the name and the `player`
    /// parameter; a player with no guards is a no-op.
    fn remove_all_guard_positions(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [player] = args else {
            return Err(self.inner.error(REMOVE_ALL, Failure::Signature));
        };
        Self::contract(
            &self.inner,
            REMOVE_ALL,
            &["player"],
            "nothing",
            false,
            Some("unit"),
        )?;
        let natives = self.inner.program.natives();
        if natives.get(REMOVE_ALL).map(|n| &n.source) != natives.get(REMOVE).map(|n| &n.source) {
            return Err(self.inner.error(REMOVE_ALL, Failure::Source));
        }
        let Value::Handle(owner) = player else {
            return Ok(Value::Null);
        };
        self.player_settings(*owner)?;
        let units: Vec<HandleId> = self
            .guards
            .as_ref()
            .map(|state| {
                state
                    .records
                    .iter()
                    .filter(|(_, guard)| guard.owner == *owner)
                    .map(|(id, _)| *id)
                    .collect()
            })
            .unwrap_or_default();
        for unit in units {
            if matches!(self.inner.entry(unit)?, Entry::Unit { .. }) {
                self.release_guard_position(unit, REMOVE_ALL)?;
            }
        }
        Ok(Value::Null)
    }

    fn release_guard_position(&mut self, unit: HandleId, name: &str) -> Result<(), Error> {
        if self.guards.as_ref().and_then(|s| s.get(unit)).is_none() {
            return Ok(());
        }
        // The native manager sends its stop order even for a repeated release.
        // Like explicit Stop, this cancels any active static timed-facing relation.
        self.steer_canceling_static_heading(unit, None, name)?;
        self.release_campaign_guard_post(unit);
        self.cancel_patrol(unit);
        self.cancel_inventory_order(unit);
        self.clear_combat_target(unit);
        if let Some(state) = &mut self.guards
            && let Some((_, g)) = state.records.iter_mut().find(|(id, _)| *id == unit)
        {
            g.released = true;
            g.returning = false;
            g.chase_since = None;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn id() -> HandleId {
        HandleId::new(std::num::NonZeroU64::new(7).unwrap())
    }
    #[test]
    fn maximum_pursuit_distance_bypasses_attack_resets_but_not_release_or_point_orders() {
        let rules = ReturnRules {
            distance: 3.,
            maximum: Some(7.),
            timeout: 100.,
        };
        let mut guard = UnitGuard::new(id(), [0., 0.], 0.);
        assert_eq!(
            guard.plan([7., 0.], 1., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        guard.attacked(1.);
        let mut released = guard;
        released.released = true;
        let mut ordered = guard;
        assert_eq!(
            released.plan([8., 0.], 1., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert_eq!(
            ordered.plan([8., 0.], 1., false, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert_eq!(
            guard.plan([8., 0.], 1., true, true, 1., rules).unwrap(),
            Decision::Return
        );
    }
    #[test]
    fn pause_does_not_spend_the_guard_chase_timeout() {
        let mut guard = UnitGuard::new(id(), [0., 0.], 0.);
        let rules = ReturnRules {
            distance: 10.,
            maximum: None,
            timeout: 5.,
        };
        assert_eq!(
            guard.plan([20., 0.], 1., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        guard.resumed(2., 12.);
        assert_eq!(
            guard.plan([20., 0.], 12., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert_eq!(
            guard.plan([20., 0.], 16., true, true, 1., rules).unwrap(),
            Decision::Return
        );
    }
    #[test]
    fn guard_return_uses_authored_distance_time_attack_reset_and_release() {
        let rules = ReturnRules {
            distance: 10.,
            maximum: None,
            timeout: 3.,
        };
        let mut g = UnitGuard::new(id(), [0., 0.], 0.);
        assert_eq!(
            g.plan([5., 0.], 0., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert_eq!(
            g.plan([11., 0.], 1., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        g.attacked(3.);
        assert_eq!(
            g.plan([15., 0.], 5., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert_eq!(
            g.plan([15., 0.], 6., true, true, 1., rules).unwrap(),
            Decision::Return
        );
        assert_eq!(
            g.plan([10., 0.], 7., false, true, 1., rules).unwrap(),
            Decision::Wait
        );
        assert_eq!(
            g.plan([0.5, 0.], 8., false, false, 1., rules).unwrap(),
            Decision::Continue
        );
        g.released = true;
        assert_eq!(
            g.plan([100., 0.], 20., true, true, 1., rules).unwrap(),
            Decision::Continue
        );
        assert!(g.plan([0., 0.], 19., false, false, 1., rules).is_err());
    }
}
