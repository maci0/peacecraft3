//! Ordinary source-bound autocast ON and OFF transitions on canonical ability instances.
use super::*;
use crate::playercolor_host::objects::unit_buff::{ActiveBuff, BuffTraits};
use crate::playercolor_host::objects::unit_construction::AutocastConstructionAction;
use crate::playercolor_host::objects::{
    ActiveAutocastRepair, PreparedDefaultAutocast, TimedAutocastBuff, TimedBuffEffect,
};
use pcx_script::ScriptCall;

#[derive(Clone, Copy, Default)]
struct WoundedTargs {
    exclude_structure: bool,
    require_organic: bool,
    require_mech_or_struct: bool,
    allow_structure: bool,
    allow_mechanical: bool,
}

struct PreparedToggle {
    unit: HandleId,
    alias: [u8; 4],
    revision: u64,
    /// `Some` for an ON order: the decoded ON behaviour and the game time of the first tick.
    on: Option<(
        crate::autocast_rules::Enable,
        f64,
        Option<crate::native_game_clock::Point>,
    )>,
    /// Same-group abilities of the unit that are ON and are switched OFF by this ON.
    peers: Vec<[u8; 4]>,
}

struct PreparedHealCast {
    caster: HandleId,
    target: HandleId,
    new_caster_mana: f32,
    new_target_life: f32,
}

struct PreparedCurseCast {
    caster: HandleId,
    target: HandleId,
    order: i32,
    cast_delay: f32,
    retry_delay: f32,
}

struct PreparedTimedBuffCast {
    caster: HandleId,
    target: HandleId,
    rawcode: [u8; 4],
    new_caster_mana: f32,
    expires_at: f64,
    effect: TimedBuffEffect,
    positive: bool,
}

struct PreparedRepairStart {
    worker: HandleId,
    owner: HandleId,
    target: HandleId,
    life_rate: f32,
    gold_interval: Option<f64>,
    lumber_interval: Option<f64>,
}

struct PreparedRepairWalk {
    worker: HandleId,
    target_pos: [f32; 2],
    reach: f32,
    retry_delay: f32,
}

struct PreparedAssistConstruction {
    worker: HandleId,
    site: HandleId,
    retry_delay: f32,
}

struct PreparedAutocastTick {
    next_legacy: f64,
    next_native: Option<crate::native_game_clock::Point>,
    heal: Option<PreparedHealCast>,
    curse: Option<PreparedCurseCast>,
    timed_buff: Option<PreparedTimedBuffCast>,
    repair: Option<PreparedRepairStart>,
    repair_walk: Option<PreparedRepairWalk>,
    assist_construction: Option<PreparedAssistConstruction>,
}

/// Flips `alias` away from or back to its `UnitAbilities.auto` default.
fn set_autocast(abilities: &mut UnitAbilities, alias: [u8; 4], on: bool) {
    let (back_to_default, flipped) = if on {
        (
            &mut abilities.autocast_disabled,
            &mut abilities.autocast_enabled,
        )
    } else {
        (
            &mut abilities.autocast_enabled,
            &mut abilities.autocast_disabled,
        )
    };
    match back_to_default.iter().position(|a| *a == alias) {
        Some(at) => {
            back_to_default.remove(at);
        }
        None => flipped.push(alias),
    }
}

impl ObjectHost {
    pub(in super::super) fn prepare_default_autocast(
        &self,
        record: &ExecutedUnit,
    ) -> Result<Vec<PreparedDefaultAutocast>, Error> {
        let fail = |detail| {
            self.inner
                .error("CreateUnit", Failure::UnitActivity(detail))
        };
        let Some(input) = self.units.as_ref().and_then(|u| u.heroes.as_ref()) else {
            return Ok(Vec::new());
        };
        let Ok(rules) = &input.rules.autocast else {
            return Ok(Vec::new());
        };
        let Some(abilities) = &record.abilities else {
            return Ok(Vec::new());
        };
        let defaults = ability_list(&record.definition, "auto", input.budget.abilities_per_unit)
            .map_err(fail)?;
        if defaults.is_empty() {
            return Ok(Vec::new());
        }
        let mut ticks = Vec::new();
        for (alias, rank) in abilities.levels() {
            if rank <= 0 {
                continue;
            }
            let code = self.ability_data_text(alias, "code").map_err(fail)?;
            if !defaults
                .iter()
                .any(|default| default.as_slice() == code.as_bytes())
            {
                continue;
            }
            let enable = rules
                .classes
                .iter()
                .find(|class| class.code.as_slice() == code.as_bytes())
                .and_then(|class| class.enable)
                .ok_or_else(|| {
                    fail(format!(
                        "default autocast activation of {alias:?} is not admitted"
                    ))
                })?;
            if !enable.first_tick.is_finite() || enable.first_tick < 0.0 {
                return Err(fail(
                    "default autocast delay must be finite and nonnegative".into(),
                ));
            }
            ticks
                .try_reserve(1)
                .map_err(|_| fail("default autocast allocation failed".into()))?;
            let now = self
                .timer_game_time()
                .ok_or_else(|| fail("default autocast needs the game clock".into()))?;
            let native = self.prepare_native_autocast_delay(enable.first_tick)?;
            ticks.push((alias, now + f64::from(enable.first_tick), native));
        }
        if !ticks.is_empty() && self.timer_game_time().is_none() {
            return Err(fail("default autocast needs the game clock".into()));
        }
        Ok(ticks)
    }

    pub(crate) fn immediate_order_id(&self, name: &str, args: &[Value]) -> Option<i32> {
        let [_, order] = args else { return None };
        match (name, order) {
            ("IssueImmediateOrder", Value::Str(s)) => self.order_registry.as_ref()?.id(s),
            ("IssueImmediateOrderById", Value::Int(id)) => Some(*id),
            _ => None,
        }
    }
    fn recognizes_autocast(&self, order: i32) -> bool {
        self.units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .and_then(|a| a.rules.autocast.as_ref().ok())
            .is_some_and(|r| r.classes.iter().any(|c| c.on == order || c.off == order))
    }

    pub(in super::super::super) fn autocast_class_on_order(&self, code: &[u8], order: i32) -> bool {
        self.units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .and_then(|a| a.rules.autocast.as_ref().ok())
            .is_some_and(|r| r.classes.iter().any(|c| c.code == code && c.on == order))
    }

    pub(in super::super::super) fn set_unit_autocast_flag(
        &mut self,
        unit: HandleId,
        alias: [u8; 4],
        on: bool,
    ) -> Result<(), Error> {
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(abilities) = record.abilities.as_mut()
        {
            set_autocast(abilities, alias, on);
            if let Some(next_rev) = abilities.autocast_revision.checked_add(1) {
                abilities.autocast_revision = next_rev;
            }
        }
        Ok(())
    }
    pub(crate) fn autocast_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let order = self.immediate_order_id(name, args)?;
        if !self.recognizes_autocast(order) {
            return None;
        }
        Some((|| {
            if let Some(enabled) = self.try_enable_immolation(name, args, order)? {
                return Ok(Value::Bool(enabled));
            }
            let Some(prepared) = self.prepare_autocast_toggle(name, args, order)? else {
                return Ok(Value::Bool(false));
            };
            self.commit_autocast_toggle(name, order, prepared)?;
            Ok(Value::Bool(true))
        })())
    }
    /// No implicit false default: untouched state comes from the unit's authored auto list.
    pub fn unit_autocast_enabled(
        &self,
        unit: HandleId,
        alias: [u8; 4],
    ) -> Result<Option<bool>, Error> {
        let record = self.executed_unit(unit)?;
        let Some(abilities) = &record.abilities else {
            return Ok(None);
        };
        if abilities.level(alias) <= 0 {
            return Ok(None);
        }
        let rules = self
            .heroes_admission()
            .map_err(|e| self.hero_error("autocast", e))?;
        let native = rules
            .rules
            .autocast
            .as_ref()
            .map_err(|e| self.hero_error("autocast", e.clone()))?;
        let code = self
            .ability_data_text(alias, "code")
            .map_err(|e| self.hero_error("autocast", e))?;
        let Some(class) = native
            .classes
            .iter()
            .find(|c| c.code.as_slice() == code.as_bytes())
        else {
            return Ok(None);
        };
        self.autocast_state(record, alias, class.code).map(Some)
    }
    /// UnitAbilities `auto` lists ability codes, which can differ from the alias (ACrd is code Arai).
    fn autocast_state(
        &self,
        record: &ExecutedUnit,
        alias: [u8; 4],
        code: [u8; 4],
    ) -> Result<bool, Error> {
        let rules = self
            .heroes_admission()
            .map_err(|e| self.hero_error("autocast", e))?;
        let abilities = record.abilities.as_ref().expect("checked by the caller");
        let defaults = ability_list(&record.definition, "auto", rules.budget.abilities_per_unit)
            .map_err(|e| self.hero_error("autocast", e))?;
        Ok(
            (defaults.contains(&code) && !abilities.autocast_disabled.contains(&alias))
                || abilities.autocast_enabled.contains(&alias),
        )
    }
    /// The ON abilities of `unit` that share `group` with `alias`; the shared ON handler switches
    /// these OFF (`0xb99a80` calls `0x6d9270` with the group of the enabled ability).
    fn autocast_group_peers(
        &self,
        record: &ExecutedUnit,
        alias: [u8; 4],
        group: u32,
        groups: &[([u8; 4], u32)],
    ) -> Result<Vec<[u8; 4]>, Error> {
        let mut peers = Vec::new();
        if group == 0 {
            return Ok(peers);
        }
        let abilities = record.abilities.as_ref().expect("checked by the caller");
        for (other, rank) in abilities.levels() {
            if rank <= 0 || other == alias {
                continue;
            }
            let code = self
                .ability_data_text(other, "code")
                .map_err(|e| self.hero_error("autocast", e))?;
            let Some(&(code, _)) = groups
                .iter()
                .find(|&&(c, g)| c.as_slice() == code.as_bytes() && g == group)
            else {
                continue;
            };
            if self.autocast_state(record, other, code)? {
                peers.push(other);
            }
        }
        Ok(peers)
    }
    fn prepare_autocast_toggle(
        &self,
        name: &str,
        args: &[Value],
        order: i32,
    ) -> Result<Option<PreparedToggle>, Error> {
        let fail = |s: String| self.inner.error(name, Failure::UnitActivity(s));
        let unit = match args.first() {
            Some(Value::Null) => return Ok(None),
            Some(Value::Handle(u)) => *u,
            _ => return Err(fail("unit required".into())),
        };
        match self.inner.entry(unit)? {
            Entry::RemovedUnit { .. } => return Ok(None),
            Entry::Unit { .. } => {}
            _ => return Err(self.inner.error(name, Failure::WrongFamily)),
        }
        let input = self
            .units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .ok_or_else(|| fail("autocast ability source not admitted".into()))?;
        let rules = input.rules.autocast.as_ref().map_err(|e| fail(e.clone()))?;
        let class = rules
            .classes
            .iter()
            .find(|c| c.on == order || c.off == order)
            .ok_or_else(|| fail("autocast order is not admitted".into()))?
            .clone();
        if self
            .order_registry
            .as_ref()
            .is_none_or(|r| r.binding().image_sha256 != rules.image_sha256)
        {
            return Err(fail("autocast/order source differs".into()));
        }
        let record = self.executed_unit(unit)?;
        let Some(abilities) = &record.abilities else {
            return Err(fail("autocast unit abilities not admitted".into()));
        };
        let (tables, overlay) = (&input.tables, &input.overlay);
        let mut selected = None;
        for (alias, rank) in abilities.levels() {
            if rank <= 0 {
                continue;
            }
            let code = self.ability_data_text(alias, "code").map_err(fail)?;
            if code.as_bytes() != class.code {
                continue;
            }
            // Most toggles author Orderon/Orderoff; Immolation authors only Order/Unorder; the Mana
            // Battery authors neither (only its cast order `recharge`), so its ON and OFF ids come
            // from the class alone.
            let authored = |key| crate::ability_profile::profiles(tables, overlay, alias, key);
            let keys = if !authored("Orderoff").map_err(fail)?.is_empty() {
                Some(("Orderon", "Orderoff"))
            } else if !authored("Unorder").map_err(fail)?.is_empty() {
                Some(("Order", "Unorder"))
            } else {
                None
            };
            for (key, wanted) in keys
                .into_iter()
                .flat_map(|(on_key, off_key)| [(on_key, class.on), (off_key, class.off)])
            {
                let profile = authored(key).map_err(fail)?;
                if profile.len() != 1
                    || self.order_registry.as_ref().and_then(|r| r.id(&profile[0])) != Some(wanted)
                {
                    return Err(fail(format!(
                        "autocast {alias:?} {key} differs from selected native class"
                    )));
                }
            }
            if selected.replace(alias).is_some() {
                return Err(fail("ambiguous autocast ability instances".into()));
            }
        }
        let Some(alias) = selected else {
            return Ok(None);
        };
        let turning_on = order == class.on;
        let enable = if turning_on {
            Some(class.enable.ok_or_else(|| {
                fail(format!(
                    "autocast enabling of {alias:?} not implemented: its ON handler differs from the decoded shape"
                ))
            })?)
        } else {
            None
        };
        // ON of an enabled ability and OFF of a disabled one return false without a change.
        if self.unit_autocast_enabled(unit, alias)? != Some(!turning_on) {
            return Ok(None);
        }
        if record.combat.as_ref().is_some_and(|c| c.dead)
            || record.vitals.is_some_and(|v| v.life <= 0.)
            || record.paused_since.is_some()
        {
            return Ok(None);
        }
        if record.cached
            || record.summoned
            || record.illusion.is_some()
            || record.admitted_order.is_some()
            || self.unit_has_effect_history(unit)
        {
            return Err(fail(format!(
                "autocast ordinary state unsupported: unit {unit:?}, ability {alias:?}"
            )));
        }
        let revision = abilities
            .autocast_revision
            .checked_add(1)
            .ok_or_else(|| fail("autocast revision exhausted".into()))?;
        let (on, peers) = match enable {
            Some(enable) => {
                let now = self
                    .timer_game_time()
                    .ok_or_else(|| fail("autocast ON needs the game clock".into()))?;
                let peers =
                    self.autocast_group_peers(record, alias, enable.group, &rules.groups)?;
                (
                    Some((
                        enable,
                        now + f64::from(enable.first_tick),
                        self.prepare_native_autocast_delay(enable.first_tick)?,
                    )),
                    peers,
                )
            }
            None => (None, Vec::new()),
        };
        Ok(Some(PreparedToggle {
            unit,
            alias,
            revision,
            on,
            peers,
        }))
    }
    fn commit_autocast_toggle(
        &mut self,
        name: &str,
        order: i32,
        prepared: PreparedToggle,
    ) -> Result<(), Error> {
        let PreparedToggle {
            unit,
            alias,
            revision,
            on,
            peers,
        } = prepared;
        let route = self
            .prepare_steer_unit_in_range(unit, None, 0., name)?
            .ok_or_else(|| {
                self.inner.error(
                    name,
                    Failure::UnitActivity("autocast order cannot interrupt activity".into()),
                )
            })?;
        let events = self.prepare_ability_events(
            unit,
            "EVENT_UNIT_ISSUED_ORDER",
            "EVENT_PLAYER_UNIT_ISSUED_ORDER",
        )?;
        self.reserve_game_event_delivery(events.len())?;
        self.reserve_steer_commits(1, name)?;
        self.autocast_ticks
            .try_reserve(1)
            .map_err(|_| self.inner.error(name, Failure::Capacity))?;
        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
            let abilities = record.abilities.as_mut().expect("checked");
            // Every transition pushes at most once per list: the ability and each peer.
            let reserved = abilities
                .autocast_disabled
                .try_reserve(1 + peers.len())
                .and_then(|()| abilities.autocast_enabled.try_reserve(1));
            if reserved.is_err() {
                return Err(self.inner.error(name, Failure::Capacity));
            }
        }
        self.commit_steer_unit(unit, route, name)?;
        self.unit_ordered(unit);
        self.cancel_inventory_order(unit);
        self.clear_combat_target(unit);
        let context = (unit, revision);
        if let Entry::Unit { record } = self.inner.entry_mut(unit)? {
            let abilities = record.abilities.as_mut().expect("checked");
            set_autocast(abilities, alias, on.is_some());
            for &peer in &peers {
                set_autocast(abilities, peer, false);
            }
            abilities.autocast_revision = revision;
            abilities.autocast_order = (!events.is_empty()).then_some((revision, order));
        }
        self.autocast_ticks
            .retain(|&(u, a, _, _)| u != unit || !(a == alias || peers.contains(&a)));
        if on.is_none() {
            self.clear_immolation_alias(unit, alias);
        }
        if let Some((_, first_tick, native)) = on {
            self.autocast_ticks.push((unit, alias, first_tick, native));
        }
        self.commit_ability_events(
            events,
            crate::playercolor_host::EventSubject {
                unit: Some(unit),
                issued_order: Some(order),
                autocast: Some(context),
                ..Default::default()
            },
        );
        Ok(())
    }
    fn prepare_native_autocast_delay(
        &self,
        delay: f32,
    ) -> Result<Option<crate::native_game_clock::Point>, Error> {
        self.native_game_point()
            .map(|now| {
                self.native_game_clock
                    .as_ref()
                    .expect("native clock")
                    .rules()
                    .simple_deadline(now, delay)
            })
            .transpose()
            .map_err(|e| self.inner.error("autocast", Failure::GameClock(e)))
    }
    fn autocast_deadline(
        &self,
        tick: &(
            HandleId,
            [u8; 4],
            f64,
            Option<crate::native_game_clock::Point>,
        ),
    ) -> f64 {
        if self.native_clock_driving() {
            tick.3.map_or(tick.2, |point| {
                self.native_game_clock
                    .as_ref()
                    .expect("native clock")
                    .rules()
                    .seconds(point)
            })
        } else {
            tick.2
        }
    }
    pub(crate) fn next_autocast_boundary(&self, until: f64) -> Option<f64> {
        let now = self.timer_game_time()?;
        let tick_next = self
            .autocast_ticks
            .iter()
            .filter(|(unit, _, _, _)| matches!(self.inner.entry(*unit), Ok(Entry::Unit { .. })))
            .map(|tick| self.autocast_deadline(tick).max(now))
            .filter(|due| *due <= until)
            .min_by(f64::total_cmp);
        let buff_next = self
            .timed_autocast_buffs
            .iter()
            .filter(|buff| matches!(self.inner.entry(buff.target), Ok(Entry::Unit { .. })))
            .map(|buff| buff.expires_at.max(now))
            .filter(|due| *due <= until)
            .min_by(f64::total_cmp);
        let repair_next = self
            .autocast_repairs
            .iter()
            .filter(|r| {
                matches!(self.inner.entry(r.worker), Ok(Entry::Unit { .. }))
                    && matches!(self.inner.entry(r.target), Ok(Entry::Unit { .. }))
            })
            .flat_map(|r| [r.next_gold_at, r.next_lumber_at])
            .flatten()
            .map(|due| due.max(now))
            .filter(|due| *due <= until)
            .min_by(f64::total_cmp);
        [tick_next, buff_next, repair_next]
            .into_iter()
            .flatten()
            .min_by(f64::total_cmp)
    }

    pub(crate) fn timed_autocast_armor_bonus(&self, unit: HandleId) -> f32 {
        let counts = self
            .executed_unit(unit)
            .is_ok_and(|record| record.illusion.is_none());
        self.timed_autocast_buffs
            .iter()
            .filter(|buff| buff.target == unit)
            .map(|buff| match buff.effect {
                TimedBuffEffect::FaerieFire { armor_reduction } => -armor_reduction,
                TimedBuffEffect::InnerFire { armor_bonus, .. } if counts => armor_bonus,
                _ => 0.0,
            })
            .sum()
    }

    pub(crate) fn timed_autocast_attack_speed_bonus(&self, unit: HandleId) -> f32 {
        if !self
            .executed_unit(unit)
            .is_ok_and(|record| record.illusion.is_none())
        {
            return 0.0;
        }
        self.timed_autocast_buffs
            .iter()
            .filter(|buff| buff.target == unit)
            .map(|buff| match buff.effect {
                TimedBuffEffect::Bloodlust { attack_speed, .. } => attack_speed,
                _ => 0.0,
            })
            .sum()
    }

    #[allow(dead_code)]
    pub(crate) fn timed_autocast_move_speed_bonus(&self, unit: HandleId) -> f32 {
        if !self
            .executed_unit(unit)
            .is_ok_and(|record| record.illusion.is_none())
        {
            return 0.0;
        }
        self.timed_autocast_buffs
            .iter()
            .filter(|buff| buff.target == unit)
            .map(|buff| match buff.effect {
                TimedBuffEffect::Bloodlust { move_speed, .. } => move_speed,
                _ => 0.0,
            })
            .sum()
    }

    pub(crate) fn timed_autocast_life_regen(&self, unit: HandleId) -> f64 {
        if !self
            .executed_unit(unit)
            .is_ok_and(|record| record.illusion.is_none())
        {
            return 0.0;
        }
        self.timed_autocast_buffs
            .iter()
            .filter(|buff| buff.target == unit)
            .map(|buff| match buff.effect {
                TimedBuffEffect::InnerFire { life_regen, .. } => f64::from(life_regen),
                _ => 0.0,
            })
            .sum()
    }

    pub(crate) fn timed_autocast_damage_fraction(&self, unit: HandleId) -> f32 {
        if !self
            .executed_unit(unit)
            .is_ok_and(|record| record.illusion.is_none())
        {
            return 0.0;
        }
        self.timed_autocast_buffs
            .iter()
            .filter(|buff| buff.target == unit)
            .map(|buff| match buff.effect {
                TimedBuffEffect::InnerFire {
                    damage_fraction, ..
                } => damage_fraction,
                _ => 0.0,
            })
            .sum()
    }

    /// Evaluates due automatic-cast ticks and expires due timed autocast buffs (`Bblo`/`Bfae`/`Binf`).
    pub(crate) fn advance_autocast(&mut self, now: f64) -> Result<(), Error> {
        let mut expired = Vec::new();
        let mut kept = Vec::with_capacity(self.timed_autocast_buffs.len());
        for buff in self.timed_autocast_buffs.drain(..) {
            let live = matches!(self.inner.entry(buff.target), Ok(Entry::Unit { .. }));
            if !live {
                continue;
            }
            if buff.expires_at <= now {
                expired.push((buff.target, buff.rawcode));
            } else {
                kept.push(buff);
            }
        }
        self.timed_autocast_buffs = kept;
        for (target, rawcode) in expired {
            self.detach_unit_buff(target, rawcode);
        }
        let mut active_repairs = std::mem::take(&mut self.autocast_repairs);
        let mut kept_repairs = Vec::with_capacity(active_repairs.len());
        for mut repair in active_repairs.drain(..) {
            let worker_ok = self.executed_unit(repair.worker).is_ok_and(|u| {
                u.shown
                    && u.paused_since.is_none()
                    && !u.combat.as_ref().is_some_and(|c| c.dead)
                    && u.vitals.is_none_or(|v| v.life > 0.0)
            });
            let target_vitals = self.executed_unit(repair.target).ok().and_then(|u| {
                (u.shown && !u.combat.as_ref().is_some_and(|c| c.dead))
                    .then_some(u.vitals?)
                    .filter(|v| v.life > 0.0 && v.life < v.max_life)
            });
            let (true, Some(vitals)) = (worker_ok, target_vitals) else {
                continue;
            };
            let dt = (now - repair.last_at).max(0.0);
            repair.last_at = now;
            let mut charges = [0i32; 2];
            let mut still_funded = true;
            if let (Some(interval), Some(next_at)) =
                (repair.gold_interval, repair.next_gold_at.as_mut())
                && *next_at <= now
            {
                let steps = (((now - *next_at) / interval).floor() as i32).saturating_add(1);
                charges[0] = steps;
                *next_at += f64::from(steps) * interval;
            }
            if let (Some(interval), Some(next_at)) =
                (repair.lumber_interval, repair.next_lumber_at.as_mut())
                && *next_at <= now
            {
                let steps = (((now - *next_at) / interval).floor() as i32).saturating_add(1);
                charges[1] = steps;
                *next_at += f64::from(steps) * interval;
            }
            if charges[0] > 0 || charges[1] > 0 {
                match self.prepare_construction_debit_after(repair.owner, charges, None) {
                    Ok(Some(credit)) => self.apply_resource_credit(credit),
                    Ok(None) | Err(_) => still_funded = false,
                }
            }
            if !still_funded {
                continue;
            }
            let new_life = (vitals.life + repair.life_rate * (dt as f32)).min(vitals.max_life);
            if let Entry::Unit { record } = self.inner.entry_mut(repair.target)?
                && let Some(target_vitals) = record.vitals.as_mut()
            {
                target_vitals.life = new_life;
            }
            if new_life < vitals.max_life {
                kept_repairs.push(repair);
            }
        }
        self.autocast_repairs = kept_repairs;
        let inner = &self.inner;
        self.autocast_ticks
            .retain(|&(unit, _, _, _)| matches!(inner.entry(unit), Ok(Entry::Unit { .. })));
        let due_indices: Vec<usize> = self
            .autocast_ticks
            .iter()
            .enumerate()
            .filter_map(|(idx, tick)| (self.autocast_deadline(tick) <= now).then_some(idx))
            .collect();
        if due_indices.is_empty() {
            return Ok(());
        }
        let unit_count = self.executed_units().count();
        let per_tick_work = unit_count.saturating_mul(128).saturating_add(1024);
        for idx in due_indices {
            let mut work = per_tick_work;
            let (unit, alias, due, _) = self.autocast_ticks[idx];
            let prepared = self.prepare_autocast_retry(unit, alias, due, now, &mut work)?;
            if let Some(heal) = prepared.heal {
                if let Entry::Unit { record } = self.inner.entry_mut(heal.caster)?
                    && let Some(vitals) = record.vitals.as_mut()
                {
                    vitals.mana = heal.new_caster_mana;
                }
                if let Entry::Unit { record } = self.inner.entry_mut(heal.target)?
                    && let Some(vitals) = record.vitals.as_mut()
                {
                    vitals.life = heal.new_target_life;
                }
            }
            if let Some(tb) = prepared.timed_buff {
                if let Entry::Unit { record } = self.inner.entry_mut(tb.caster)?
                    && let Some(vitals) = record.vitals.as_mut()
                {
                    vitals.mana = tb.new_caster_mana;
                }
                if let Some(existing) = self
                    .timed_autocast_buffs
                    .iter_mut()
                    .find(|b| b.target == tb.target && b.rawcode == tb.rawcode)
                {
                    existing.expires_at = tb.expires_at;
                    existing.effect = tb.effect;
                } else {
                    self.timed_autocast_buffs.push(TimedAutocastBuff {
                        target: tb.target,
                        rawcode: tb.rawcode,
                        expires_at: tb.expires_at,
                        effect: tb.effect,
                    });
                    self.attach_unit_buff(
                        tb.target,
                        ActiveBuff::new(
                            tb.rawcode,
                            BuffTraits {
                                positive: tb.positive,
                                negative: !tb.positive,
                                magic: true,
                                magic_decoded: true,
                                auto_dispellable: true,
                                ..BuffTraits::default()
                            },
                        ),
                    )?;
                }
            }
            if let Some(repair) = prepared.repair {
                let charges = [
                    i32::from(repair.gold_interval.is_some()),
                    i32::from(repair.lumber_interval.is_some()),
                ];
                let debit = if charges[0] > 0 || charges[1] > 0 {
                    match self.prepare_construction_debit_after(repair.owner, charges, None) {
                        Ok(Some(credit)) => {
                            self.apply_resource_credit(credit);
                            true
                        }
                        Ok(None) | Err(_) => false,
                    }
                } else {
                    true
                };
                if debit {
                    self.autocast_repairs.retain(|r| r.worker != repair.worker);
                    self.autocast_repairs.push(ActiveAutocastRepair {
                        worker: repair.worker,
                        owner: repair.owner,
                        target: repair.target,
                        life_rate: repair.life_rate,
                        gold_interval: repair.gold_interval,
                        lumber_interval: repair.lumber_interval,
                        next_gold_at: repair.gold_interval.map(|iv| now + iv),
                        next_lumber_at: repair.lumber_interval.map(|iv| now + iv),
                        last_at: now,
                    });
                }
            }
            if let Some(assist) = prepared.assist_construction {
                let enrolled = self.resume_unit_construction(assist.worker, assist.site)?;
                if !enrolled {
                    let (next_legacy, next_native) =
                        self.compute_autocast_rearm(now, assist.retry_delay)?;
                    self.autocast_ticks[idx].2 = next_legacy;
                    self.autocast_ticks[idx].3 = next_native;
                    continue;
                }
            }
            if let Some(walk) = prepared.repair_walk {
                let route = self.prepare_steer_unit_in_range(
                    walk.worker,
                    Some(walk.target_pos),
                    walk.reach,
                    "autocast",
                )?;
                if let Some(route) = route {
                    self.reserve_steer_commits(1, "autocast")?;
                    self.commit_steer_unit(walk.worker, route, "autocast")?;
                    self.unit_ordered(walk.worker);
                    self.clear_combat_target(walk.worker);
                } else {
                    let (next_legacy, next_native) =
                        self.compute_autocast_rearm(now, walk.retry_delay)?;
                    self.autocast_ticks[idx].2 = next_legacy;
                    self.autocast_ticks[idx].3 = next_native;
                    continue;
                }
            }
            if let Some(curse) = prepared.curse {
                let accepted = self.order_curse(curse.caster, curse.target, curse.order)?;
                let delay = if accepted {
                    curse.cast_delay
                } else {
                    curse.retry_delay
                };
                let (next_legacy, next_native) = self.compute_autocast_rearm(now, delay)?;
                self.autocast_ticks[idx].2 = next_legacy;
                self.autocast_ticks[idx].3 = next_native;
                continue;
            }
            self.autocast_ticks[idx].2 = prepared.next_legacy;
            self.autocast_ticks[idx].3 = prepared.next_native;
        }
        Ok(())
    }

    fn compute_autocast_rearm(
        &self,
        now: f64,
        delay: f32,
    ) -> Result<(f64, Option<crate::native_game_clock::Point>), Error> {
        let fail = |detail: String| self.inner.error("autocast", Failure::UnitActivity(detail));
        let next_native = self.prepare_native_autocast_delay(delay)?;
        let clock = self
            .units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .and_then(|a| a.rules.autocast.as_ref().ok())
            .and_then(|r| r.clock.as_ref());
        let next_legacy = match clock {
            Some(clock) if now.is_finite() && f64::from(now as f32) == now => {
                clock.deadline(now, delay).map_err(fail)?
            }
            _ => now + f64::from(delay),
        };
        Ok((next_legacy, next_native))
    }

    fn prepare_autocast_retry(
        &self,
        unit: HandleId,
        alias: [u8; 4],
        due: f64,
        now: f64,
        work: &mut usize,
    ) -> Result<PreparedAutocastTick, Error> {
        let unimplemented = || {
            self.inner.error(
                "autocast",
                Failure::UnitActivity(format!(
                    "automatic cast of {} on {unit:?} fell due at game time {due}: target acquisition and the cast are not implemented",
                    String::from_utf8_lossy(&alias)
                )),
            )
        };
        let fail = |detail: String| {
            self.inner.error(
                "autocast",
                Failure::UnitActivity(format!(
                    "automatic cast of {} on {unit:?} fell due at game time {due}: {detail}",
                    String::from_utf8_lossy(&alias)
                )),
            )
        };
        let Some(rules) = self
            .units
            .as_ref()
            .and_then(|u| u.heroes.as_ref())
            .and_then(|a| a.rules.autocast.as_ref().ok())
        else {
            return Err(unimplemented());
        };
        let code = self.ability_data_text(alias, "code").map_err(fail)?;
        let Some(class) = rules
            .classes
            .iter()
            .find(|c| c.code.as_slice() == code.as_bytes())
        else {
            return Err(unimplemented());
        };
        let (Some(tick), Some(filter)) = (class.tick, &class.negative_filter) else {
            return Err(unimplemented());
        };
        if !tick.retry.is_finite() || tick.retry <= 0.0 {
            return Err(fail("retry delay must be finite and positive".into()));
        }
        let caster = self.executed_unit(unit)?;
        // Native `0xb9d120` skips acquisition and rearms `0xd01c2` with `TickTiming::retry`
        // (`0xb9d22a`) when readiness or owner flags prevent casting (hidden/paused/dead).
        let rearm_after = |delay: f32| -> Result<PreparedAutocastTick, Error> {
            let (next_legacy, next_native) = self.compute_autocast_rearm(now, delay)?;
            Ok(PreparedAutocastTick {
                next_legacy,
                next_native,
                heal: None,
                curse: None,
                timed_buff: None,
                repair: None,
                repair_walk: None,
                assist_construction: None,
            })
        };
        let rearm = || rearm_after(tick.retry);
        if !caster.shown
            || caster.paused_since.is_some()
            || caster.combat.as_ref().is_some_and(|c| c.dead)
            || caster.vitals.is_some_and(|v| v.life <= 0.0)
        {
            return rearm();
        }
        // Native `0xb9d120` also skips acquisition and rearms (`0xb9d22a`) when `+0x3e0`
        // readiness (`0xb4a530`) sees insufficient mana for the ability's authored `Cost`.
        if let Some(rank) = caster.abilities.as_ref().map(|a| a.level(alias))
            && let Some(vitals) = caster.vitals
            && let Ok(cell) =
                self.hero_ability_level_cell_including_marker(alias, "Cost", rank, FieldKind::Int)
            && let Ok(cost) = cell.trim().parse::<f32>()
            && cost.is_finite()
            && cost > 0.0
            && vitals.mana < cost
        {
            return rearm();
        }
        let scan = caster
            .position
            .zip(self.unit_collision_radius(unit, "autocast").ok())
            .filter(|(_, col)| col.is_finite() && *col >= 0.0)
            .and_then(|(pos, col)| {
                let rank = caster.abilities.as_ref()?.level(alias);
                let cell = self
                    .hero_ability_level_cell_including_marker(alias, "Rng", rank, FieldKind::Unreal)
                    .ok()?;
                let range = cell.trim().parse::<f32>().ok()?;
                (range.is_finite() && range >= 0.0).then_some((pos, col, range))
            });
        let candidate_dist_sq = |candidate_id: HandleId, candidate_pos: Option<[f32; 2]>| {
            let (Some((cp, cc, cr)), Some(tp)) = (scan, candidate_pos) else {
                return None;
            };
            let tc = self.unit_collision_radius(candidate_id, "autocast").ok()?;
            if !tc.is_finite() || tc < 0.0 {
                return None;
            }
            let dx = f64::from(tp[0]) - f64::from(cp[0]);
            let dy = f64::from(tp[1]) - f64::from(cp[1]);
            let cast_limit = f64::from(cr) + f64::from(cc) + f64::from(tc);
            let scan_limit = cast_limit + 1.0;
            let dist_sq = dx * dx + dy * dy;
            Some((
                dist_sq,
                dist_sq <= cast_limit * cast_limit,
                dist_sq <= scan_limit * scan_limit,
            ))
        };
        let out_of_scan_range = |candidate_id: HandleId, candidate_pos: Option<[f32; 2]>| {
            candidate_dist_sq(candidate_id, candidate_pos).is_some_and(|(_, _, in_scan)| !in_scan)
        };
        match filter {
            crate::autocast_rules::NegativeFilter::NeverSelects
            | crate::autocast_rules::NegativeFilter::ReactiveOnly => {}
            crate::autocast_rules::NegativeFilter::WoundedUnit {
                threshold,
                skip_under_construction,
                reject_dead,
            } => {
                let shared_spells = if *skip_under_construction {
                    None
                } else {
                    self.source_constant_enumerand("ALLIANCE_SHARED_SPELLS", "alliancetype")
                        .ok()
                };
                let targs = self.wounded_targs_flags(caster, alias);
                let mut best_heal: Option<(HandleId, f64, bool, f32, f32, f32)> = None;
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if !candidate.shown {
                        continue;
                    }
                    if (*reject_dead || !*skip_under_construction)
                        && (candidate.combat.as_ref().is_some_and(|c| c.dead)
                            || candidate.vitals.is_some_and(|v| v.life <= 0.0))
                    {
                        continue;
                    }
                    let is_building = Self::unit_is_building(&candidate.definition);
                    let is_mechanical = Self::unit_is_mechanical(&candidate.definition);
                    if targs.exclude_structure && is_building {
                        continue;
                    }
                    if targs.require_organic && is_mechanical {
                        continue;
                    }
                    if targs.require_mech_or_struct
                        && !((targs.allow_structure && is_building)
                            || (targs.allow_mechanical && is_mechanical))
                    {
                        continue;
                    }
                    if candidate.illusion.is_some() {
                        continue;
                    }
                    let dist_info = candidate_dist_sq(candidate_id, candidate.position);
                    if dist_info.is_some_and(|(_, _, in_scan)| !in_scan) {
                        continue;
                    }
                    if candidate
                        .vitals
                        .is_some_and(|v| v.regen.life_per_second < 0.0)
                    {
                        continue;
                    }
                    if let Some(kind) = shared_spells
                        && caster.owner != candidate.owner
                        && self.alliance_explicitly_is(
                            caster.owner,
                            candidate.owner,
                            kind,
                            false,
                            work,
                        )
                    {
                        continue;
                    }
                    if caster.owner != candidate.owner
                        && let Ok(passive) =
                            self.source_constant_enumerand("ALLIANCE_PASSIVE", "alliancetype")
                        && self.alliance_explicitly_is(
                            caster.owner,
                            candidate.owner,
                            passive,
                            false,
                            work,
                        )
                        && self.targs_only_friend_like(caster, alias)
                    {
                        continue;
                    }
                    if *skip_under_construction {
                        // `0xbb59f6..0xbb5a73` (`CAbilityRepair`): skip when target costs gold or
                        // lumber and the caster's owner holds less than 1 unit of that resource.
                        let lacks_resource = |cost_col: &str, resource: &str| -> bool {
                            let Ok(cost) =
                                crate::player_unit_cost::amount(&candidate.definition, cost_col)
                            else {
                                return false;
                            };
                            cost > 0
                                && matches!(
                                    self.player_resource_value(caster.owner, resource),
                                    Ok(Some(amount)) if amount < 1
                                )
                        };
                        if lacks_resource("goldcost", "PLAYER_STATE_RESOURCE_GOLD")
                            || lacks_resource("lumbercost", "PLAYER_STATE_RESOURCE_LUMBER")
                        {
                            continue;
                        }
                    }
                    if *skip_under_construction && candidate.construction.is_some() {
                        match self.autocast_construction_action(unit, candidate_id)? {
                            AutocastConstructionAction::Skip => {
                                continue;
                            }
                            AutocastConstructionAction::Enroll => {
                                let mut prepared = rearm_after(tick.minimum_after_cast)?;
                                prepared.assist_construction = Some(PreparedAssistConstruction {
                                    worker: unit,
                                    site: candidate_id,
                                    retry_delay: tick.retry,
                                });
                                return Ok(prepared);
                            }
                            AutocastConstructionAction::Unsupported => {
                                return Err(fail(
                                    "construction candidate present; positive selection is not implemented"
                                        .into(),
                                ));
                            }
                        }
                    }
                    let Some(vitals) = candidate.vitals else {
                        return Err(unimplemented());
                    };
                    let missing = f32::from_bits(
                        crate::script_random::real::sub(
                            vitals.max_life.to_bits(),
                            vitals.life.to_bits(),
                        )
                        .map_err(|e| fail(format!("missing-life arithmetic: {e}")))?,
                    );
                    if !missing.is_finite() || missing < *threshold || missing <= 0.0 {
                        continue;
                    }
                    if *skip_under_construction {
                        if self
                            .autocast_repairs
                            .iter()
                            .any(|r| r.worker == unit && r.target == candidate_id)
                        {
                            return rearm();
                        }
                        let (_, in_cast_range) =
                            dist_info.map_or((0.0, true), |(d, in_cast, _)| (d, in_cast));
                        if !in_cast_range {
                            if let (Some(target_pos), Some((_, caster_col, cast_range)), Ok(tc)) = (
                                candidate.position,
                                scan,
                                self.unit_collision_radius(candidate_id, "autocast"),
                            ) && tc.is_finite()
                                && tc >= 0.0
                            {
                                let mut prepared = rearm_after(tick.minimum_after_cast)?;
                                prepared.repair_walk = Some(PreparedRepairWalk {
                                    worker: unit,
                                    target_pos,
                                    reach: cast_range + caster_col + tc,
                                    retry_delay: tick.retry,
                                });
                                return Ok(prepared);
                            }
                            return Err(fail(
                                "wounded candidate present; positive selection is not implemented"
                                    .into(),
                            ));
                        }
                        let rank = caster
                            .abilities
                            .as_ref()
                            .ok_or_else(|| fail("ability state not admitted".into()))?
                            .level(alias);
                        let read_opt_f32 = |stem: &str| -> Result<f32, Error> {
                            let cell = self
                                .hero_ability_level_cell_including_marker(
                                    alias,
                                    stem,
                                    rank,
                                    FieldKind::Unreal,
                                )
                                .map_err(fail)?;
                            let trimmed = cell.trim();
                            if trimmed.is_empty() || matches!(trimmed, "-" | "_") {
                                return Ok(0.0);
                            }
                            let v = trimmed
                                .parse::<f32>()
                                .map_err(|_| fail(format!("{stem}{rank} is not numeric")))?;
                            if !v.is_finite() || v < 0.0 {
                                return Err(fail(format!(
                                    "{stem}{rank} must be finite and non-negative"
                                )));
                            }
                            Ok(v)
                        };
                        let cost_ratio = read_opt_f32("DataA")?;
                        let time_ratio = read_opt_f32("DataB")?;
                        let cooldown = read_opt_f32("Cool")?;
                        let gold_cost =
                            crate::player_unit_cost::amount(&candidate.definition, "goldcost")
                                .unwrap_or(0)
                                .max(0) as f32;
                        let lumber_cost =
                            crate::player_unit_cost::amount(&candidate.definition, "lumbercost")
                                .unwrap_or(0)
                                .max(0) as f32;
                        let reptm = crate::player_unit_cost::amount(&candidate.definition, "reptm")
                            .map_err(fail)?;
                        let min_repair_time = self
                            .units
                            .as_ref()
                            .and_then(|u| u.heroes.as_ref())
                            .and_then(|a| a.rules.autocast.as_ref().ok())
                            .and_then(|r| r.min_repair_time);
                        let raw_repair_time = (reptm as f32) * time_ratio;
                        let repair_time = match min_repair_time {
                            Some(floor) => raw_repair_time.max(floor),
                            None => raw_repair_time,
                        };
                        if !repair_time.is_finite() || repair_time <= 0.0 {
                            return Err(fail(format!(
                                "repair duration invalid for {candidate_id:?}"
                            )));
                        }
                        let gold_total = gold_cost * cost_ratio;
                        let lumber_total = lumber_cost * cost_ratio;
                        let life_rate = vitals.max_life / repair_time;
                        let gold_interval =
                            (gold_total > 0.0).then(|| f64::from(repair_time / gold_total));
                        let lumber_interval =
                            (lumber_total > 0.0).then(|| f64::from(repair_time / lumber_total));
                        let delay = cooldown.max(tick.minimum_after_cast);
                        let mut prepared = rearm_after(delay)?;
                        prepared.repair = Some(PreparedRepairStart {
                            worker: unit,
                            owner: caster.owner,
                            target: candidate_id,
                            life_rate,
                            gold_interval,
                            lumber_interval,
                        });
                        return Ok(prepared);
                    }
                    if class.cooldown_pad.is_none() {
                        return Err(fail(
                            "wounded candidate present; positive selection is not implemented"
                                .into(),
                        ));
                    }
                    let (dist_sq, in_cast_range) =
                        dist_info.map_or((0.0, true), |(d, in_cast, _)| (d, in_cast));
                    let ratio = if vitals.max_life > 0.0 {
                        vitals.life / vitals.max_life
                    } else {
                        f32::INFINITY
                    };
                    // `0xbed270`: prefer candidates within cast range; among in-range candidates
                    // pick the lowest `life / max_life` ratio; among out-of-range pick nearest.
                    let beats = match best_heal {
                        None => true,
                        Some((_, best_dist, best_in_range, best_ratio, _, _)) => {
                            if in_cast_range {
                                !best_in_range || ratio < best_ratio
                            } else {
                                !best_in_range && dist_sq < best_dist
                            }
                        }
                    };
                    if beats {
                        best_heal = Some((
                            candidate_id,
                            dist_sq,
                            in_cast_range,
                            ratio,
                            vitals.life,
                            vitals.max_life,
                        ));
                    }
                }
                if let Some((target_id, _, _, _, target_life, target_max_life)) = best_heal {
                    let cooldown_pad = class.cooldown_pad.expect("checked above");
                    let rank = caster
                        .abilities
                        .as_ref()
                        .ok_or_else(|| fail("ability state not admitted".into()))?
                        .level(alias);
                    let caster_vitals = caster
                        .vitals
                        .ok_or_else(|| fail("caster vitals not admitted".into()))?;
                    let read_f32 = |stem: &str, kind: FieldKind| -> Result<f32, Error> {
                        let cell = self
                            .hero_ability_level_cell_including_marker(alias, stem, rank, kind)
                            .map_err(fail)?;
                        let v = match cell.trim() {
                            "" | "-" | "_" => 0.0,
                            text => text
                                .parse::<f32>()
                                .map_err(|_| fail(format!("{stem}{rank} is not numeric")))?,
                        };
                        if !v.is_finite() || v < 0.0 {
                            return Err(fail(format!(
                                "{stem}{rank} must be finite and non-negative"
                            )));
                        }
                        Ok(v)
                    };
                    let heal_amount = read_f32("DataA", FieldKind::Unreal)?;
                    let cooldown = read_f32("Cool", FieldKind::Unreal)?;
                    let mana_cost = read_f32("Cost", FieldKind::Int)?;
                    if caster_vitals.mana < mana_cost {
                        return rearm();
                    }
                    let new_caster_mana = f32::from_bits(
                        crate::script_random::real::sub(
                            caster_vitals.mana.to_bits(),
                            mana_cost.to_bits(),
                        )
                        .map_err(|e| fail(format!("heal mana debit arithmetic: {e}")))?,
                    )
                    .max(0.0);
                    let new_target_life = f32::from_bits(
                        crate::script_random::real::add(
                            target_life.to_bits(),
                            heal_amount.to_bits(),
                        )
                        .map_err(|e| fail(format!("heal life arithmetic: {e}")))?,
                    )
                    .min(target_max_life);
                    let padded_cooldown = f32::from_bits(
                        crate::script_random::real::add(cooldown.to_bits(), cooldown_pad.to_bits())
                            .map_err(|e| fail(format!("heal cooldown arithmetic: {e}")))?,
                    );
                    let delay = padded_cooldown.max(tick.minimum_after_cast);
                    let mut prepared = rearm_after(delay)?;
                    prepared.heal = Some(PreparedHealCast {
                        caster: unit,
                        target: target_id,
                        new_caster_mana,
                        new_target_life,
                    });
                    return Ok(prepared);
                }
            }
            crate::autocast_rules::NegativeFilter::AttackingUnit {
                data_gate,
                help_response_alliance,
            } => {
                if let Some((column, empty_data)) = data_gate {
                    let rank = caster
                        .abilities
                        .as_ref()
                        .ok_or_else(|| fail("ability state not admitted".into()))?
                        .level(alias);
                    let cell = self
                        .hero_ability_level_cell_including_marker(
                            alias,
                            column,
                            rank,
                            FieldKind::Bool,
                        )
                        .map_err(fail)?;
                    let value = match cell.trim() {
                        "" | "-" | "_" => *empty_data,
                        text => text
                            .parse::<f32>()
                            .map_err(|_| fail(format!("{column} cell is not numeric")))?,
                    };
                    if !value.is_finite() || value != *empty_data {
                        return Err(fail(
                            "attack-target gate is inactive; positive selection is not implemented"
                                .into(),
                        ));
                    }
                }
                let rank = caster
                    .abilities
                    .as_ref()
                    .ok_or_else(|| fail("ability state not admitted".into()))?
                    .level(alias);
                let buff_ids: Vec<[u8; 4]> = self
                    .hero_ability_level_cell_including_marker(
                        alias,
                        "BuffID",
                        rank,
                        FieldKind::Token,
                    )
                    .ok()
                    .into_iter()
                    .flat_map(|cell| {
                        cell.split(',')
                            .filter_map(|tok| <[u8; 4]>::try_from(tok.trim().as_bytes()).ok())
                            .collect::<Vec<_>>()
                    })
                    .collect();
                let mut best_target: Option<(HandleId, f64)> = None;
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if !candidate.shown
                        || candidate.combat.as_ref().is_some_and(|c| c.dead)
                        || candidate.vitals.is_some_and(|v| v.life <= 0.0)
                    {
                        continue;
                    }
                    if matches!(code.as_bytes(), b"Ablo" | b"ACbl" | b"Afzy" | b"Ainf")
                        && candidate.illusion.is_some()
                    {
                        continue;
                    }
                    if let Some(min_ratio) = class.min_life_ratio
                        && let Some(vitals) = candidate.vitals
                        && vitals.max_life > 0.0
                        && vitals.life / vitals.max_life <= min_ratio
                    {
                        continue;
                    }
                    if buff_ids
                        .iter()
                        .any(|&buff| self.unit_buffs.has_buff(candidate_id, buff))
                    {
                        continue;
                    }
                    let dist_info = candidate_dist_sq(candidate_id, candidate.position);
                    if dist_info.is_some_and(|(_, _, in_scan)| !in_scan) {
                        continue;
                    }
                    let Some(combat) = &candidate.combat else {
                        return Err(unimplemented());
                    };
                    if let Some(victim) = combat.target {
                        let qualifying = match help_response_alliance {
                            Some(kind) => {
                                self.slow_attack_victim_response(unit, victim, *kind, work)?
                            }
                            None => true,
                        };
                        if qualifying {
                            let dist_sq = dist_info.map_or(0.0, |(d, _, _)| d);
                            if best_target.is_none_or(|(_, best_d)| dist_sq < best_d) {
                                best_target = Some((candidate_id, dist_sq));
                            }
                        }
                    }
                }
                if let Some((target_id, _)) = best_target {
                    let cast_order =
                        self.hero_ability_profiles(alias, "Order")
                            .ok()
                            .and_then(|orders| {
                                orders.into_iter().find_map(|name| {
                                    self.order_registry
                                        .as_ref()
                                        .and_then(|r| r.id(&name))
                                        .filter(|&id| self.curse_order_claimed(id))
                                })
                            });
                    if let Some(order) = cast_order {
                        let cool = match self.hero_ability_level_cell_including_marker(
                            alias,
                            "Cool",
                            rank,
                            FieldKind::Unreal,
                        ) {
                            Ok(cell) => match cell.trim() {
                                "" | "-" | "_" => 0.0,
                                text => {
                                    let value = text
                                        .parse::<f32>()
                                        .map_err(|_| fail(format!("Cool{rank} is not numeric")))?;
                                    if !value.is_finite() || value < 0.0 {
                                        return Err(fail(format!(
                                            "Cool{rank} must be finite and non-negative"
                                        )));
                                    }
                                    value
                                }
                            },
                            Err(why) => return Err(fail(why)),
                        };
                        let mut prepared = rearm_after(tick.retry)?;
                        prepared.curse = Some(PreparedCurseCast {
                            caster: unit,
                            target: target_id,
                            order,
                            cast_delay: cool.max(tick.minimum_after_cast),
                            retry_delay: tick.retry,
                        });
                        return Ok(prepared);
                    }
                    if matches!(
                        code.as_bytes(),
                        b"Ablo" | b"ACbl" | b"Afzy" | b"Afae" | b"ACff" | b"Ainf"
                    ) {
                        let Some(&buff_rawcode) = buff_ids.first() else {
                            return Err(fail("BuffID is missing for timed autocast buff".into()));
                        };
                        let target_is_hero = self.executed_unit(target_id)?.definition.rawcode[0]
                            .is_ascii_uppercase();
                        let caster_vitals = caster
                            .vitals
                            .ok_or_else(|| fail("caster vitals not admitted".into()))?;
                        let read_f32 = |stem: &str, kind: FieldKind| -> Result<f32, Error> {
                            let cell = self
                                .hero_ability_level_cell_including_marker(alias, stem, rank, kind)
                                .map_err(fail)?;
                            match cell.trim() {
                                "" | "-" | "_" => Ok(0.0),
                                text => {
                                    let v = text.parse::<f32>().map_err(|_| {
                                        fail(format!("{stem}{rank} is not numeric"))
                                    })?;
                                    if !v.is_finite() || v < 0.0 {
                                        return Err(fail(format!(
                                            "{stem}{rank} must be finite and non-negative"
                                        )));
                                    }
                                    Ok(v)
                                }
                            }
                        };
                        let mana_cost = read_f32("Cost", FieldKind::Int)?;
                        if caster_vitals.mana < mana_cost {
                            return rearm();
                        }
                        let cool = read_f32("Cool", FieldKind::Unreal)?;
                        let dur_stem = if target_is_hero { "HeroDur" } else { "Dur" };
                        let duration = read_f32(dur_stem, FieldKind::Unreal)?;
                        if duration <= 0.0 {
                            return Err(fail(format!("{dur_stem}{rank} must be positive")));
                        }
                        let (effect, positive) = match code.as_bytes() {
                            b"Ablo" | b"ACbl" | b"Afzy" => (
                                TimedBuffEffect::Bloodlust {
                                    attack_speed: read_f32("DataA", FieldKind::Unreal)?,
                                    move_speed: read_f32("DataB", FieldKind::Unreal)?,
                                },
                                true,
                            ),
                            b"Afae" | b"ACff" => (
                                TimedBuffEffect::FaerieFire {
                                    armor_reduction: read_f32("DataA", FieldKind::Unreal)?,
                                },
                                false,
                            ),
                            b"Ainf" => (
                                TimedBuffEffect::InnerFire {
                                    damage_fraction: read_f32("DataA", FieldKind::Unreal)?,
                                    armor_bonus: read_f32("DataB", FieldKind::Unreal)?,
                                    life_regen: read_f32("DataC", FieldKind::Unreal)?,
                                },
                                true,
                            ),
                            _ => unreachable!(),
                        };
                        let new_caster_mana = f32::from_bits(
                            crate::script_random::real::sub(
                                caster_vitals.mana.to_bits(),
                                mana_cost.to_bits(),
                            )
                            .map_err(|e| fail(format!("timed buff mana debit arithmetic: {e}")))?,
                        )
                        .max(0.0);
                        let delay = cool.max(tick.minimum_after_cast);
                        let mut prepared = rearm_after(delay)?;
                        prepared.timed_buff = Some(PreparedTimedBuffCast {
                            caster: unit,
                            target: target_id,
                            rawcode: buff_rawcode,
                            new_caster_mana,
                            expires_at: now + f64::from(duration),
                            effect,
                            positive,
                        });
                        return Ok(prepared);
                    }
                    return Err(fail(
                        "attacking candidate present; positive selection is not implemented".into(),
                    ));
                }
            }
            crate::autocast_rules::NegativeFilter::CorpseTarget => {
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if out_of_scan_range(candidate_id, candidate.position) {
                        continue;
                    }
                    let Some(combat) = &candidate.combat else {
                        return Err(unimplemented());
                    };
                    if combat.dead || candidate.vitals.is_some_and(|v| v.life <= 0.0) {
                        // `0xb9651d..0xb96530`: only dead raisable corpses qualify (not
                        // non-raisable heroes/structures or dying/dissipating/hidden phases).
                        let eligible = candidate.decay.as_ref().is_none_or(|d| {
                            d.raises
                                && matches!(
                                    d.phase,
                                    crate::unit_decay::Phase::Flesh
                                        | crate::unit_decay::Phase::Bone
                                )
                        });
                        if eligible {
                            return Err(fail(
                                "corpse candidate present; positive selection is not implemented"
                                    .into(),
                            ));
                        }
                    }
                    if let Some(abilities) = &candidate.abilities {
                        for (ab, rank) in abilities.levels() {
                            if rank > 0
                                && self.ability_data_text(ab, "code").ok().as_deref()
                                    == Some("Amel")
                            {
                                return Err(fail(
                                    "corpse-carrier unit present; positive selection is not implemented"
                                        .into(),
                                ));
                            }
                        }
                    }
                }
            }
            crate::autocast_rules::NegativeFilter::AirUnit => {
                let rank = caster
                    .abilities
                    .as_ref()
                    .ok_or_else(|| fail("ability state not admitted".into()))?
                    .level(alias);
                let cell = self
                    .hero_ability_level_cell_including_marker(
                        alias,
                        "targs",
                        rank,
                        FieldKind::Token,
                    )
                    .map_err(fail)?;
                let mut has_air = false;
                let mut has_other = false;
                let mut has_enemy = false;
                let mut has_friend_like = false;
                for raw in cell.split(',') {
                    match raw.trim().to_ascii_lowercase().as_str() {
                        "" | "-" | "_" => {}
                        "air" => has_air = true,
                        "enemy" => has_enemy = true,
                        "friend" | "self" | "all" => has_friend_like = true,
                        "ground" | "structure" | "item" | "debris" => {
                            has_other = true;
                        }
                        _ => {}
                    }
                }
                if !has_air || has_other {
                    return Err(fail(
                        "Web targs is not air-only; positive selection is not implemented".into(),
                    ));
                }
                let enemy_only = has_enemy && !has_friend_like;
                let passive = enemy_only
                    .then(|| {
                        self.source_constant_enumerand("ALLIANCE_PASSIVE", "alliancetype")
                            .ok()
                    })
                    .flatten();
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if !candidate.shown
                        || candidate.combat.as_ref().is_some_and(|c| c.dead)
                        || candidate.vitals.is_some_and(|v| v.life <= 0.0)
                    {
                        continue;
                    }
                    if enemy_only
                        && (candidate.owner == caster.owner
                            || passive.is_some_and(|kind| {
                                self.alliance_explicitly_is(
                                    caster.owner,
                                    candidate.owner,
                                    kind,
                                    true,
                                    work,
                                )
                            }))
                    {
                        continue;
                    }
                    if out_of_scan_range(candidate_id, candidate.position) {
                        continue;
                    }
                    if self.unit_buffs.has_buff(candidate_id, *b"Bweb") {
                        continue;
                    }
                    let movement = crate::playercolor_host::objects::unit_positions::text(
                        &candidate.definition,
                        SlkId::UnitData,
                        "movetp",
                    )
                    .map_err(|_| unimplemented())?;
                    if movement == "fly" {
                        return Err(fail(
                            "air candidate present; positive Web selection is not implemented"
                                .into(),
                        ));
                    }
                }
            }
            crate::autocast_rules::NegativeFilter::DispellableBuff => {
                // `Aadm` (`0xb9f8c0` -> `0x6d76a0`) and `Asps` (`0xbf8400` -> `0xbf9040` ->
                // `0x6d77e0`) filter per candidate within scan range by `ALLIANCE_SHARED_SPELLS`
                // (`0x69df20`): allies check negative magic buffs, enemies check positive magic
                // buffs. Both skip auras and timed-life buffs; `Aadm` also requires
                // `auto_dispellable` and damages summoned units. `Bprg` returns 0 from slot
                // `+0x1d8` (`0xb9da00`), so `self.purges` is non-magic and never matches.
                let is_spell_steal = code.as_bytes() == b"Asps";
                let shared_spells_kind = self
                    .source_constant_enumerand("ALLIANCE_SHARED_SPELLS", "alliancetype")
                    .ok();
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if !candidate.shown
                        || candidate.combat.as_ref().is_some_and(|c| c.dead)
                        || candidate.vitals.is_some_and(|v| v.life <= 0.0)
                    {
                        continue;
                    }
                    if out_of_scan_range(candidate_id, candidate.position) {
                        continue;
                    }
                    let shared_spells = candidate.owner == caster.owner
                        || shared_spells_kind.is_some_and(|kind| {
                            self.alliance_explicitly_is(
                                caster.owner,
                                candidate.owner,
                                kind,
                                true,
                                work,
                            )
                        });
                    let want_positive = !shared_spells;
                    let want_negative = shared_spells;
                    // All `unit_curse_host` effects (`Slow`, `Polymorph`, `DarkConversion`) are
                    // negative debuffs (`unit_curse_host.rs:1354`), so `0x6d76a0` / `0x6d77e0`
                    // only match them on `ALLIANCE_SHARED_SPELLS` allies (`want_negative`).
                    if self.unit_buffs.has_dispellable_buff(
                        candidate_id,
                        want_positive,
                        want_negative,
                        !is_spell_steal,
                    ) || (want_negative
                        && self
                            .curses
                            .as_ref()
                            .is_some_and(|c| c.has_active_on(candidate_id)))
                        || (!is_spell_steal
                            && !shared_spells
                            && self.unit_expirations.contains_key(&candidate_id))
                    {
                        return Err(fail(
                            "active buff or timed unit present; positive Abolish Magic selection is not implemented"
                                .into(),
                        ));
                    }
                    if !shared_spells && candidate.illusion.is_some() {
                        return Err(fail(
                            "illusion candidate present; positive Abolish Magic selection is not implemented"
                                .into(),
                        ));
                    }
                }
            }
            crate::autocast_rules::NegativeFilter::ParasiteTarget => {
                let rank = caster
                    .abilities
                    .as_ref()
                    .ok_or_else(|| fail("ability state not admitted".into()))?
                    .level(alias);
                let enemy_only = self
                    .hero_ability_level_cell_including_marker(
                        alias,
                        "targs",
                        rank,
                        FieldKind::Token,
                    )
                    .ok()
                    .is_some_and(|cell| {
                        let mut has_enemy = false;
                        let mut has_friend_like = false;
                        for raw in cell.split(',') {
                            match raw.trim().to_ascii_lowercase().as_str() {
                                "enemy" => has_enemy = true,
                                "friend" | "self" | "all" => has_friend_like = true,
                                _ => {}
                            }
                        }
                        has_enemy && !has_friend_like
                    });
                let passive = enemy_only
                    .then(|| {
                        self.source_constant_enumerand("ALLIANCE_PASSIVE", "alliancetype")
                            .ok()
                    })
                    .flatten();
                for (candidate_id, candidate) in self.executed_units() {
                    *work = work
                        .checked_sub(1)
                        .ok_or_else(|| fail("autocast evaluation work budget exhausted".into()))?;
                    if !candidate.shown
                        || candidate.combat.as_ref().is_some_and(|c| c.dead)
                        || candidate.vitals.is_some_and(|v| v.life <= 0.0)
                    {
                        continue;
                    }
                    if out_of_scan_range(candidate_id, candidate.position) {
                        continue;
                    }
                    if enemy_only
                        && (candidate.owner == caster.owner
                            || passive.is_some_and(|kind| {
                                self.alliance_explicitly_is(
                                    caster.owner,
                                    candidate.owner,
                                    kind,
                                    true,
                                    work,
                                )
                            }))
                    {
                        continue;
                    }
                    // `0xc99e70` rejects `[target+0x454] & 0x04` (`UNIT_TYPE_SUMMONED`, table
                    // `0xe6eae0`) with error `0x9f`.
                    if candidate.summoned {
                        continue;
                    }
                    // `0xc99e3f..0xc99e55`: skip targets already carrying `BNpa`.
                    if self.unit_buffs.has_buff(candidate_id, *b"BNpa") {
                        continue;
                    }
                    return Err(fail(
                        "parasite candidate present; positive selection is not implemented".into(),
                    ));
                }
            }
        }
        rearm()
    }

    fn targs_only_friend_like(&self, caster: &ExecutedUnit, alias: [u8; 4]) -> bool {
        let Some(rank) = caster.abilities.as_ref().map(|a| a.level(alias)) else {
            return false;
        };
        let Ok(cell) =
            self.hero_ability_level_cell_including_marker(alias, "targs", rank, FieldKind::Token)
        else {
            return false;
        };
        let mut has_friend = false;
        let mut has_enemy_or_neutral = false;
        for raw in cell.split(',') {
            match raw.trim().to_ascii_lowercase().as_str() {
                "friend" | "self" => has_friend = true,
                "enemy" | "neutral" | "all" => has_enemy_or_neutral = true,
                _ => {}
            }
        }
        has_friend && !has_enemy_or_neutral
    }

    fn wounded_targs_flags(&self, caster: &ExecutedUnit, alias: [u8; 4]) -> WoundedTargs {
        let Some(rank) = caster.abilities.as_ref().map(|a| a.level(alias)) else {
            return WoundedTargs::default();
        };
        let Ok(cell) =
            self.hero_ability_level_cell_including_marker(alias, "targs", rank, FieldKind::Token)
        else {
            return WoundedTargs::default();
        };
        let mut has_all = false;
        let mut has_structure = false;
        let mut has_organic = false;
        let mut has_mechanical = false;
        for raw in cell.split(',') {
            match raw.trim().to_ascii_lowercase().as_str() {
                "all" => has_all = true,
                "structure" => has_structure = true,
                "organic" => has_organic = true,
                "mechanical" => has_mechanical = true,
                _ => {}
            }
        }
        WoundedTargs {
            exclude_structure: !has_all && !has_structure,
            require_organic: !has_all && has_organic && !has_mechanical,
            require_mech_or_struct: !has_all && !has_organic && (has_mechanical || has_structure),
            allow_structure: has_all || has_structure,
            allow_mechanical: has_all || has_mechanical,
        }
    }

    fn unit_is_building(definition: &Definition) -> bool {
        definition.fields.values().any(|f| {
            f.metadata.as_ref().is_some_and(|m| {
                matches!(
                    &m.source,
                    FieldSource::Column { slk: SlkId::UnitBalance, column } if column == "isbldg"
                )
            }) && matches!(&f.value, Ok(FieldValue::Cell(s)) if s.trim() == "1")
        })
    }

    fn unit_is_mechanical(definition: &Definition) -> bool {
        definition.fields.values().any(|f| {
            f.metadata.as_ref().is_some_and(|m| {
                matches!(
                    &m.source,
                    FieldSource::Column { slk: SlkId::UnitBalance, column } if column == "type"
                )
            }) && matches!(&f.value, Ok(FieldValue::Cell(s)) if s.split(',').any(|t| t.trim().eq_ignore_ascii_case("mechanical")))
        })
    }

    fn alliance_explicitly_is(
        &self,
        caster_owner: HandleId,
        candidate_owner: HandleId,
        kind: i32,
        expected: bool,
        work: &mut usize,
    ) -> bool {
        let Ok(caster) = self.player_settings(caster_owner) else {
            return false;
        };
        let Ok(candidate) = self.player_settings(candidate_owner) else {
            return false;
        };
        let mut explicit = None;
        for (other, setting, value) in &caster.alliances {
            let Some(next) = work.checked_sub(1) else {
                return false;
            };
            *work = next;
            if *other == candidate.identity
                && self.inner.symbolic_value(*setting, "alliancetype").ok() == Some(kind)
            {
                if explicit.is_some_and(|old| old != *value) {
                    return false;
                }
                explicit = Some(*value);
            }
        }
        explicit == Some(expected)
    }

    pub(crate) fn begin_synchronous_autocast_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, Error> {
        let Some(order) = self.immediate_order_id(name, args) else {
            return Ok(None);
        };
        if !self.recognizes_autocast(order) {
            return Ok(None);
        }
        if let Some(enabled) = self.try_enable_immolation(name, args, order)? {
            return Ok(Some(ScriptCall::Return(Value::Bool(enabled))));
        }
        let Some(prepared) = self.prepare_autocast_toggle(name, args, order)? else {
            return Ok(Some(ScriptCall::Return(Value::Bool(false))));
        };
        self.prepare_synchronous_frame(name)?;
        self.begin_synchronous_delivery();
        let result = self.commit_autocast_toggle(name, order, prepared);
        let events = self.take_synchronous_delivery().ok_or_else(|| {
            self.inner.error(
                name,
                Failure::TriggerState("autocast synchronous batch missing"),
            )
        })?;
        result?;
        self.begin_synchronous_events_with_result(events, Value::Bool(true))
            .map(Some)
    }
    #[cfg(test)]
    pub(crate) fn test_set_curse_slow(&mut self, unit: HandleId, buff: [u8; 4], expires_at: f64) {
        self.curses = Some(
            crate::playercolor_host::objects::unit_curse::State::test_with_slow(
                unit, buff, expires_at,
            ),
        );
    }

    #[cfg(test)]
    pub(crate) fn test_advance_autocast(&mut self, now: f64) -> Result<(), Error> {
        self.advance_autocast(now)
    }

    #[cfg(test)]
    pub(crate) fn test_collision_radius(&self, unit: HandleId) -> f32 {
        self.unit_collision_radius(unit, "autocast").unwrap()
    }

    #[cfg(test)]
    pub(crate) fn set_test_decay(
        &mut self,
        unit: HandleId,
        decay: Option<crate::unit_decay::State>,
    ) {
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(unit) {
            record.decay = decay;
        }
    }

    pub(crate) fn settle_autocast_event(&mut self, context: Option<(HandleId, u64)>) {
        let Some(context) = context else { return };
        if self.autocast_event_pending(context) {
            return;
        }
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(context.0)
            && let Some(abilities) = &mut record.abilities
            && abilities
                .autocast_order
                .is_some_and(|(revision, _)| revision == context.1)
        {
            abilities.autocast_order = None;
        }
    }
}
