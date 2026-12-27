use super::{Error, Failure, ObjectHost};
use crate::script_random::{
    engine_seed::{
        EngineSeedPolicy, RaceResolutionPolicy, StartupRandomPolicies, WanderDelayPolicy,
    },
    order::{CallSite, DrawLog, DrawRecord},
    profile::Policy,
    state::{self, PrimaryCheckpoint, State},
};
use pcx_script::{HandleId, Value};
use std::sync::Arc;

#[path = "script_random_checkpoint.rs"]
mod checkpoint;

pub(super) struct Random {
    policy: Arc<Policy>,
    max_secondary: usize,
    state: Option<State>,
    /// Caller sequence in execution order. Reseeds clear it with the state;
    /// refused calls record nothing.
    order: DrawLog,
    /// Optional source-bound startup consumer policies (24-row race resolution,
    /// `CAbilityWander` duration draw, and `CAbilityAttack` initial scan draw).
    startup_policies: Option<StartupRandomPolicies>,
}

impl ObjectHost {
    pub(super) fn random_policy(&self) -> Option<Arc<Policy>> {
        self.random.as_ref().map(|r| Arc::clone(&r.policy))
    }
    /// Parameters and an allocation ceiling admit the three declarations. State
    /// begins at explicit new-game initialization or an executed `SetRandomSeed`.
    pub fn with_script_random(
        mut self,
        policy: Arc<Policy>,
        max_secondary: usize,
    ) -> Result<Self, Error> {
        let fail = |reason| {
            self.inner
                .error("SetRandomSeed", Failure::RandomSetup(reason))
        };
        if self.random.is_some() {
            return Err(fail("already admitted"));
        }
        if policy.secondary_count > max_secondary {
            return Err(fail("secondary state exceeds allocation ceiling"));
        }
        let mut source = None;
        for (name, parameters, result) in [
            ("GetRandomInt", &["integer", "integer"][..], "integer"),
            ("GetRandomReal", &["real", "real"][..], "real"),
            ("SetRandomSeed", &["integer"][..], "nothing"),
        ] {
            Self::contract(&self.inner, name, parameters, result, false, None)?;
            let declaration = self.inner.program.natives().get(name).unwrap();
            if source
                .replace(&declaration.source)
                .is_some_and(|old| old != &declaration.source)
            {
                return Err(self.inner.error(name, Failure::Source));
            }
        }
        self.random = Some(Random {
            policy,
            max_secondary,
            state: None,
            order: DrawLog::new(),
            startup_policies: None,
        });
        Ok(self)
    }

    /// Admits source-bound startup RNG consumer policies for campaign/map startup.
    pub fn admit_startup_random_policies(
        &mut self,
        policies: StartupRandomPolicies,
    ) -> Result<(), Error> {
        let fail = |reason| {
            self.inner
                .error("startup random", Failure::RandomSetup(reason))
        };
        let random = self.random.as_mut().ok_or_else(|| fail("not admitted"))?;
        if policies.attack_init_scan.channel() >= random.policy.secondary_count {
            return Err(fail("attack init-scan channel exceeds secondary count"));
        }
        random.startup_policies = Some(policies);
        Ok(())
    }

    pub fn startup_random_policies(&self) -> Option<&StartupRandomPolicies> {
        self.random.as_ref()?.startup_policies.as_ref()
    }

    /// Runs the 24-row startup player race-resolution loop (`0x47ea50`) after
    /// `config` returns and before `main` begins. Only slots whose effective
    /// preference carries the random-race flag consume a primary draw.
    pub fn resolve_startup_player_races(&mut self) -> Result<Vec<(u32, Option<u32>)>, Error> {
        let Some(race_policy) = self
            .startup_random_policies()
            .map(|p| Arc::clone(&p.race_resolution))
        else {
            return Ok(Vec::new());
        };
        if self.script_random_state().is_none() {
            return Ok(Vec::new());
        }
        let mut resolved = Vec::new();
        resolved
            .try_reserve_exact(race_policy.slot_count() as usize)
            .map_err(|_| {
                self.inner
                    .error("race resolution", Failure::RandomSetup("allocation"))
            })?;
        for slot in 0..race_policy.slot_count() {
            let pref = self
                .player_identity(slot as i32)
                .and_then(|id| self.player_settings(id).ok())
                .and_then(|settings| settings.race_preference)
                .and_then(|handle| self.inner.symbolic_value(handle, "racepreference").ok())
                .map(|value| value as u32)
                .unwrap_or_else(|| race_policy.default_race_pref());
            let race = self.resolve_player_slot_race(slot, pref, false, &race_policy)?;
            resolved.push((slot, race));
        }
        Ok(resolved)
    }

    /// Runs unit-creation startup RNG consumers (`CAbilityAttack` `vtable[+0x310]`
    /// initial scan draw on secondary channel 2, and `CAbilityWander` duration
    /// draw on the primary stream for fresh units carrying `Awan`).
    ///
    /// Returns the soft-float initial `0xd01c1` scan delay (`cadence * draw`) when
    /// the created unit has a weapon and the host carries an admitted `NumericPolicy`,
    /// and seeds `combat.next_acquire_scan_at` / `initial_scan_pending` via
    /// [`Self::seed_initial_acquire_scan`] so `advance_combat` does not draw twice.
    pub fn on_unit_created_startup_random(
        &mut self,
        unit_id: HandleId,
    ) -> Result<Option<f32>, Error> {
        let Some((wander_policy, attack_policy)) = self
            .startup_random_policies()
            .map(|p| (Arc::clone(&p.wander_delay), Arc::clone(&p.attack_init_scan)))
        else {
            return Ok(None);
        };
        if self.script_random_state().is_none() {
            return Ok(None);
        }
        let (has_attack, has_wander) = {
            let unit = self.executed_unit(unit_id)?;
            let dead = unit.combat.as_ref().is_some_and(|c| c.dead);
            let has_attack = !dead && unit.combat.as_ref().is_some_and(|c| c.weapon.is_some());
            let has_wander = !dead
                && super::unit_creation::lists_admitted_alias(
                    &unit.definition,
                    wander_policy.ability_alias_str(),
                );
            (has_attack, has_wander)
        };
        let scan_delay = if has_attack {
            let draw = self
                .draw_random_secondary_real(attack_policy.channel(), "CAbilityAttack init scan")?;
            match self.numeric.as_ref() {
                Some(numeric) => Some(
                    attack_policy
                        .initial_scan_delay(false, draw, numeric)
                        .map_err(|error| {
                            self.inner.error(
                                "CAbilityAttack init scan",
                                Failure::UnitActivity(error.to_string()),
                            )
                        })?,
                ),
                None => None,
            }
        } else {
            None
        };
        if let Some(delay) = scan_delay {
            self.seed_initial_acquire_scan(unit_id, delay)?;
        }
        if has_wander {
            let unit_ordinal = self
                .script_random_calls()
                .map(|records| {
                    records
                        .iter()
                        .filter(|record| matches!(record.site, CallSite::Wander { .. }))
                        .count() as u32
                })
                .unwrap_or(0);
            let _ = self.draw_random_wander(unit_ordinal, &wander_policy)?;
        }
        Ok(scan_delay)
    }

    /// The supplied new-game word enters both seed helpers before any draws.
    /// Its selection remains a recreation input, independent of script reseeds.
    pub(crate) fn initialize_game_random(&mut self, seed: i32) -> Result<(), Error> {
        let fail = |failure| self.inner.error("new game", failure);
        let random = self
            .random
            .as_mut()
            .ok_or_else(|| fail(Failure::RandomSetup("not admitted")))?;
        if random.state.is_some() || !random.order.records().is_empty() {
            return Err(fail(Failure::RandomSetup("already used")));
        }
        random.state = Some(
            state::engine_seeded(&random.policy, seed as u32, random.max_secondary)
                .map_err(|error| fail(Failure::RandomState(error)))?,
        );
        Ok(())
    }

    /// Selects the raw engine seed from the source-bound accumulator/Fixed-Random-Seed
    /// policy and initializes both primary and secondary streams before any draws.
    pub fn initialize_game_random_from_slots(
        &mut self,
        seed_policy: &EngineSeedPolicy,
        map_flags: u32,
        slot_words: &[u32],
    ) -> Result<u32, Error> {
        let seed = seed_policy.select_seed(map_flags, slot_words);
        self.initialize_game_random(seed as i32)?;
        Ok(seed)
    }

    /// One player-slot race-resolution draw (`0x47ea50`), returning `1..=race_count`
    /// and recording `CallSite::RaceResolution { slot }`.
    pub fn draw_random_race_resolution(
        &mut self,
        slot: u32,
        race_count: u32,
    ) -> Result<u32, Error> {
        const CALLER: &str = "race resolution";
        let random = self.random.as_mut().ok_or_else(|| {
            self.inner
                .error(CALLER, Failure::RandomSetup("not admitted"))
        })?;
        random
            .order
            .reserve()
            .map_err(|error| self.inner.error(CALLER, Failure::RandomState(error)))?;
        let index = state::primary_die(&random.policy, &mut random.state, race_count)
            .map_err(|error| self.inner.error(CALLER, Failure::RandomState(error)))?;
        let primary_word = random.state.as_ref().map(|state| state.primary_word());
        random.order.push(DrawRecord {
            site: CallSite::RaceResolution { slot },
            primary_word,
            secondary_word: None,
        });
        Ok(index + 1)
    }

    /// Evaluates one player slot through the source-bound race-resolution policy,
    /// consuming one primary draw (`CallSite::RaceResolution { slot }`) only when
    /// the slot's effective preference carries the random-race bit.
    pub fn resolve_player_slot_race(
        &mut self,
        slot: u32,
        race_pref: u32,
        force_default: bool,
        race_policy: &RaceResolutionPolicy,
    ) -> Result<Option<u32>, Error> {
        race_policy.resolve_slot(race_pref, force_default, |count| {
            self.draw_random_race_resolution(slot, count)
                .map(|race| race - 1)
        })
    }

    /// One `CAbilityWander` duration draw (`0xbe6cb0` / `0xbe6fb0`) on the primary
    /// stream, clamped to `wander_policy.min_delay()` and recorded under
    /// `CallSite::Wander { unit }`.
    pub fn draw_random_wander(
        &mut self,
        unit: u32,
        wander_policy: &WanderDelayPolicy,
    ) -> Result<f32, Error> {
        const CALLER: &str = "CAbilityWander";
        let random = self.random.as_mut().ok_or_else(|| {
            self.inner
                .error(CALLER, Failure::RandomSetup("not admitted"))
        })?;
        random
            .order
            .reserve()
            .map_err(|error| self.inner.error(CALLER, Failure::RandomState(error)))?;
        let drawn = state::primary_range_real(
            &random.policy,
            &mut random.state,
            wander_policy.low(),
            wander_policy.high(),
        )
        .map_err(|error| self.inner.error(CALLER, Failure::RandomState(error)))?;
        let primary_word = random.state.as_ref().map(|state| state.primary_word());
        random.order.push(DrawRecord {
            site: CallSite::Wander { unit },
            primary_word,
            secondary_word: None,
        });
        Ok(wander_policy.clamp_delay(drawn))
    }

    /// One draw from the shared script RNG, as `GetRandomInt` makes.
    /// Admitted calls are appended to the caller sequence in execution order.
    pub(super) fn draw_random_integer(
        &mut self,
        low: i32,
        high: i32,
        caller: &str,
    ) -> Result<i32, Error> {
        let random = self.random.as_mut().ok_or_else(|| {
            self.inner
                .error(caller, Failure::RandomSetup("not admitted"))
        })?;
        random
            .order
            .reserve()
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let site = CallSite::gameplay(caller)
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let value = state::integer(&random.policy, &mut random.state, low, high)
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let primary_word = random.state.as_ref().map(|state| state.primary_word());
        random.order.push(DrawRecord {
            site,
            primary_word,
            secondary_word: None,
        });
        Ok(value)
    }

    /// One source-qualified gameplay die from an already retained secondary stream.
    /// The ability policy supplies the channel and sides; this does not seed or
    /// borrow the primary script stream. Admitted calls join the caller sequence.
    pub fn draw_random_secondary_die(
        &mut self,
        channel: usize,
        sides: u32,
        caller: &str,
    ) -> Result<u32, Error> {
        let random = self.random.as_mut().ok_or_else(|| {
            self.inner
                .error(caller, Failure::RandomSetup("not admitted"))
        })?;
        random
            .order
            .reserve()
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let value = state::secondary_die(&random.policy, &mut random.state, channel, sides)
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let primary_word = random.state.as_ref().map(|state| state.primary_word());
        random.order.push(DrawRecord {
            site: CallSite::SecondaryDie { channel },
            primary_word,
            secondary_word: random
                .state
                .as_ref()
                .and_then(|state| state.secondary_words().nth(channel)),
        });
        Ok(value)
    }

    /// One real in `[0, 1)` from a retained secondary stream, as the gameplay draw at `0x69a030`
    /// makes. It does not touch the primary stream and joins the caller sequence.
    pub fn draw_random_secondary_real(
        &mut self,
        channel: usize,
        caller: &str,
    ) -> Result<f32, Error> {
        let random = self.random.as_mut().ok_or_else(|| {
            self.inner
                .error(caller, Failure::RandomSetup("not admitted"))
        })?;
        random
            .order
            .reserve()
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let value = state::secondary_real(&random.policy, &mut random.state, channel)
            .map_err(|error| self.inner.error(caller, Failure::RandomState(error)))?;
        let primary_word = random.state.as_ref().map(|state| state.primary_word());
        random.order.push(DrawRecord {
            site: CallSite::SecondaryReal { channel },
            primary_word,
            secondary_word: random
                .state
                .as_ref()
                .and_then(|state| state.secondary_words().nth(channel)),
        });
        Ok(value)
    }

    pub fn script_random_state(&self) -> Option<&State> {
        self.random.as_ref()?.state.as_ref()
    }

    /// Caller sequence in execution order, oldest first. Reseeds clear it with
    /// the generator state; refused calls record nothing.
    pub fn script_random_calls(&self) -> Option<&[DrawRecord]> {
        Some(self.random.as_ref()?.order.records())
    }

    /// Save the primary word and lanes plus the caller-sequence length, so a
    /// refused combat hit can restore the draw that its damage roll consumed
    /// without copying secondary history. Restoring also drops later caller
    /// records, keeping the sequence aligned with the generator.
    pub(super) fn script_random_primary_checkpoint(&self) -> Option<PrimaryCheckpoint> {
        let random = self.random.as_ref()?;
        let state = random.state.as_ref()?;
        Some(state.primary_checkpoint(random.order.records().len()))
    }

    pub(super) fn restore_script_random_primary(&mut self, checkpoint: Option<PrimaryCheckpoint>) {
        let Some(checkpoint) = checkpoint else {
            return;
        };
        let order_len = State::checkpoint_order_len(&checkpoint);
        if let Some(random) = self.random.as_mut() {
            if let Some(state) = random.state.as_mut() {
                state.restore_primary(checkpoint);
            }
            random.order.truncate(order_len);
        }
    }

    pub(super) fn random_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if !matches!(name, "GetRandomInt" | "GetRandomReal" | "SetRandomSeed") {
            return None;
        }
        let random = self.random.as_mut()?;
        let result = match (name, args) {
            ("SetRandomSeed", [Value::Int(seed)]) => {
                state::seeded(&random.policy, *seed, random.max_secondary).map(|next| {
                    random.state = Some(next);
                    random.order.clear();
                    Value::Null
                })
            }
            ("GetRandomInt", [Value::Int(low), Value::Int(high)]) => random
                .order
                .reserve()
                .and_then(|()| state::integer(&random.policy, &mut random.state, *low, *high))
                .map(|value| {
                    let primary_word = random.state.as_ref().map(|state| state.primary_word());
                    random.order.push(DrawRecord {
                        site: CallSite::ScriptInteger,
                        primary_word,
                        secondary_word: None,
                    });
                    Value::Int(value)
                }),
            ("GetRandomReal", [Value::Real(low), Value::Real(high)]) => random
                .order
                .reserve()
                .and_then(|()| state::real(&random.policy, &mut random.state, *low, *high))
                .map(|value| {
                    let primary_word = random.state.as_ref().map(|state| state.primary_word());
                    random.order.push(DrawRecord {
                        site: CallSite::ScriptReal,
                        primary_word,
                        secondary_word: None,
                    });
                    Value::Real(value)
                }),
            _ => {
                return Some(Err(self.inner.error(
                    name,
                    Failure::RandomSetup("arguments do not match declaration"),
                )));
            }
        };
        Some(result.map_err(|error| self.inner.error(name, Failure::RandomState(error))))
    }
}

#[cfg(test)]
#[path = "script_random_host_tests.rs"]
mod tests;
