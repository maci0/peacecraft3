//! Canonical incomplete sites. Public point-order travel is a separate admission layer.
use super::{Entry, Error, EventSubject, Failure, ObjectHost};
use pcx_script::{HandleId, RealOps, Value, ast::BinOp, value::FunctionId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildUnavailable {
    Worker,
    Resources,
    Requirements,
    Limit,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildOption {
    pub kind: i32,
    pub unavailable: Option<BuildUnavailable>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildMenuCommand {
    pub ability: [u8; 4],
    pub art: String,
    pub position: [usize; 2],
    pub hotkey: Option<char>,
    pub tooltip: Result<crate::ability_profile::Tooltip, String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ConstructionPreview {
    Allowed { position: [f32; 2] },
    Blocked,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConstructionOrder {
    pub revision: u64,
    pub kind: i32,
    pub position: [f32; 2],
    pub site: Option<HandleId>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UnitConstruction {
    pub worker: Option<HandleId>,
    pub elapsed: f64,
    pub duration: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Finish,
    Cancel,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Context {
    pub site: HandleId,
    pub phase: Phase,
}

/// Reserved public request, retained on its canonical worker until site arrival.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    owner: HandleId,
    kind: i32,
    position: [f32; 2],
    gold: i32,
    lumber: i32,
    duration: i32,
    reach: f32,
    site: Option<HandleId>,
    autonomous: bool,
    linked_mine: Option<HandleId>,
}

struct PreparedBuild {
    request: Request,
    revision: u64,
    steer: super::unit_activity::PreparedSteer,
}

pub(super) struct PreparedConstructionMembership {
    site: HandleId,
    state: Site,
    debit: Option<super::players::ResourceCredit>,
    life: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AutocastConstructionAction {
    Skip,
    Enroll,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Site {
    worker: Option<HandleId>,
    assistants: Vec<Assistant>,
    assistant_rate: f32,
    assistant_period: [Option<f64>; 2],
    assistant_next: [Option<f64>; 2],
    duration: f64,
    elapsed: f64,
    through: f64,
    gold: i32,
    lumber: i32,
    initial_pending: bool,
    canceled: bool,
    autonomous: bool,
    last_life: f32,
    damaged: bool,
    fault: Option<String>,
    linked_mine: Option<HandleId>,
}

#[derive(Clone, Debug, PartialEq)]
struct Assistant {
    worker: HandleId,
    ability: [u8; 4],
    rank: i32,
    rate: f32,
    cost: [f32; 2],
}
impl Site {
    pub(super) fn owner_transfer_supported(&self) -> bool {
        // Worker-required sites are admitted through the qualified Human construction path.
        !self.autonomous
            && !self.initial_pending
            && !self.canceled
            && self.linked_mine.is_none()
            && self.fault.is_none()
    }

    pub(super) fn note_damage(&mut self) {
        self.damaged = true;
    }
}

struct Event {
    trigger: HandleId,
    filter: Option<FunctionId>,
    event: HandleId,
    player: Option<HandleId>,
}

impl ObjectHost {
    #[cfg(test)]
    pub(crate) fn construction_test_footprint_loader(
        &mut self,
        loader: impl FnMut(&str) -> Result<crate::unit_placement::Footprint, String>
        + Send
        + Sync
        + 'static,
    ) {
        self.unit_placement = Some(
            self.unit_placement
                .take()
                .expect("test placement")
                .with_footprint_loader(loader),
        );
    }

    fn construction_error(&self, why: impl Into<String>) -> Error {
        self.inner
            .error("construction", Failure::UnitActivity(why.into()))
    }
    fn construction_rules(&self) -> Result<&crate::construction_rules::Rules, Error> {
        let rules = self.admitted_construction_rules()?;
        if rules.assistant_reconfigure_horizon <= 0 {
            return Err(self.construction_error("invalid assistant reconfiguration horizon"));
        }
        Ok(rules)
    }
    fn construction_math(&self, op: BinOp, a: f32, b: f32) -> Result<f32, Error> {
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.construction_error("construction numeric policy not admitted"))?;
        if numeric.image_sha256() != &self.construction_rules()?.image_sha256 {
            return Err(self.construction_error("construction numeric/client identities differ"));
        }
        match numeric
            .binary(op, a, b)
            .map_err(|e| self.construction_error(e.to_string()))?
        {
            Value::Real(value) if value.is_finite() => Ok(value),
            _ => Err(self.construction_error("construction arithmetic is not finite real")),
        }
    }
    #[cfg(test)]
    pub(crate) fn clear_construction_test_player_admission(&mut self) {
        self.players = None;
    }
    #[cfg(test)]
    pub(crate) fn construction_test_assistant_deadlines(&self, site: HandleId) -> [Option<f64>; 2] {
        self.executed_unit(site)
            .unwrap()
            .construction
            .as_ref()
            .unwrap()
            .assistant_next
    }
    #[cfg(test)]
    pub(crate) fn construction_test_refund_event_overflow(
        &mut self,
        unit: HandleId,
        owner: HandleId,
    ) -> Result<(), Error> {
        let state =
            self.source_constant_enumerand("PLAYER_STATE_RESOURCE_LUMBER", "playerstate")?;
        let prior = self
            .prepare_training_death(unit)?
            .expect("test queued producer");
        let changes = prior.credit().expect("test ordinary refund").changes();
        self.prepare_player_state_changes_after_reserving(
            owner,
            [(state, 20)],
            usize::MAX,
            &changes,
        )
        .map(|_| ())
    }
    /// Authored build list and current readiness; malformed admission is an error.
    pub fn unit_build_options(&self, worker: HandleId) -> Result<Vec<BuildOption>, Error> {
        self.construction_rules()?;
        let record = self.executed_unit(worker)?;
        let builds = super::unit_training::profile(&record.definition, "Builds", "unitList")
            .map_err(|why| self.construction_error(why))?;
        let unavailable_worker = self.unit_construction_order(worker)?.is_some()
            || record.construction.is_some()
            || record.construction_request.is_some()
            || record.paused_since.is_some()
            || record.combat.as_ref().is_some_and(|state| state.dead)
            || record.vitals.is_none_or(|vitals| vitals.life <= 0.);
        let owner = record.owner;
        let mut result = Vec::new();
        for token in builds.split(',').filter(|token| !token.trim().is_empty()) {
            if matches!(token.trim(), "_" | "-") {
                continue;
            }
            let code: [u8; 4] = token
                .trim()
                .as_bytes()
                .try_into()
                .map_err(|_| self.construction_error("malformed Builds rawcode"))?;
            if !code.iter().all(u8::is_ascii_graphic) {
                return Err(self.construction_error("malformed Builds rawcode"));
            }
            let kind = i32::from_be_bytes(code);
            if result
                .iter()
                .any(|option: &BuildOption| option.kind == kind)
            {
                continue;
            }
            let definition = self
                .unit_catalog()?
                .resolve(code)
                .map_err(|why| self.construction_error(format!("construction catalog: {why:?}")))?;
            if !super::unit_types::structure(&definition)
                .map_err(|why| self.construction_error(why))?
            {
                return Err(self.construction_error("Builds entry is not a structure"));
            }
            let gold = self.ai_unit_amount(owner, kind, "goldcost")?;
            let lumber = self.ai_unit_amount(owner, kind, "lumbercost")?;
            let bank_gold = self
                .player_resource_value(owner, "PLAYER_STATE_RESOURCE_GOLD")?
                .ok_or_else(|| self.construction_error("construction gold not admitted"))?;
            let bank_lumber = self
                .player_resource_value(owner, "PLAYER_STATE_RESOURCE_LUMBER")?
                .ok_or_else(|| self.construction_error("construction lumber not admitted"))?;
            let unavailable = if unavailable_worker {
                Some(BuildUnavailable::Worker)
            } else if !self.training_prerequisites_met(&definition, owner)? {
                Some(BuildUnavailable::Requirements)
            } else if !self.training_limit_allows(owner, kind)? {
                Some(BuildUnavailable::Limit)
            } else if gold > bank_gold || lumber > bank_lumber {
                Some(BuildUnavailable::Resources)
            } else {
                None
            };
            result.push(BuildOption { kind, unavailable });
        }
        Ok(result)
    }

    pub fn unit_build_menu_ability(&self, worker: HandleId) -> Result<Option<[u8; 4]>, Error> {
        let definition = &self.executed_unit(worker)?.definition;
        let has_builds = definition.fields.values().any(|field| {
            field.metadata.as_ref().is_some_and(|metadata| {
                matches!(&metadata.source, pcx_objects::editor::FieldSource::Profile { key, .. }
                    if key.eq_ignore_ascii_case("Builds"))
            })
        });
        if !has_builds {
            return Ok(None);
        }
        let builds = super::unit_training::profile(definition, "Builds", "unitList")
            .map_err(|why| self.construction_error(why))?;
        let mut builder = false;
        for token in builds.split(',').map(str::trim) {
            if matches!(token, "" | "_" | "-") {
                continue;
            }
            if token.len() != 4 || !token.as_bytes().iter().all(u8::is_ascii_graphic) {
                return Err(self.construction_error("malformed Builds rawcode"));
            }
            builder = true;
        }
        if !builder {
            return Ok(None);
        }
        // Optional card discovery must not require this capability. The retained
        // admission Result remains authoritative for actual construction requests.
        if self.admitted_construction_rules().is_err() {
            return Ok(None);
        }
        Ok(self
            .construction_worker_style(worker)?
            .map(|(ability, _)| ability))
    }

    pub fn unit_build_menu_command(
        &self,
        worker: HandleId,
    ) -> Result<Option<BuildMenuCommand>, Error> {
        let Some(ability) = self.unit_build_menu_ability(worker)? else {
            return Ok(None);
        };
        self.unranked_build_menu_command(ability)
            .map(Some)
            .map_err(|why| self.construction_error(why))
    }

    pub(super) fn construction_facing(&self) -> Result<f32, Error> {
        // Source-authored default unit facing; native construction-facing equivalence remains unqualified.
        self.stock_real_constant("bj_UNIT_FACING")
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && (value / 90.).fract() == 0.)
            .ok_or_else(|| {
                self.construction_error("source default construction facing is not admitted")
            })
    }

    fn require_human_construction_worker(&self, worker: HandleId) -> Result<(), Error> {
        if !self.human_construction_worker(worker)? {
            return Err(self.construction_error("worker construction style is not admitted"));
        }
        Ok(())
    }

    fn human_construction_worker(&self, worker: HandleId) -> Result<bool, Error> {
        // shortcut: source race plus Builds selects this class; native implicit enrollment remains unqualified.
        let ability = self.construction_rules()?.human_build_ability;
        let race = self
            .ability_data_text(ability, "race")
            .map_err(|why| self.construction_error(why))?;
        let worker_race = super::unit_positions::text(
            &self.executed_unit(worker)?.definition,
            pcx_objects::editor::SlkId::UnitData,
            "race",
        )
        .map_err(|why| self.construction_error(why))?;
        if matches!(race.trim(), "" | "_" | "-") {
            return Err(self.construction_error("construction ability race is not admitted"));
        }
        Ok(worker_race.eq_ignore_ascii_case(race.trim()))
    }

    fn construction_worker_style(
        &self,
        worker: HandleId,
    ) -> Result<Option<([u8; 4], bool)>, Error> {
        if self.human_construction_worker(worker)? {
            return Ok(Some((
                self.construction_rules()?.human_build_ability,
                false,
            )));
        }
        let ability = self.construction_rules()?.undead_build_ability;
        let race = self
            .ability_data_text(ability, "race")
            .map_err(|why| self.construction_error(why))?;
        if matches!(race.trim(), "" | "_" | "-") {
            return Err(self.construction_error("construction ability race is not admitted"));
        }
        let worker_race = super::unit_positions::text(
            &self.executed_unit(worker)?.definition,
            pcx_objects::editor::SlkId::UnitData,
            "race",
        )
        .map_err(|why| self.construction_error(why))?;
        Ok(worker_race
            .eq_ignore_ascii_case(race.trim())
            .then_some((ability, true)))
    }

    pub fn preview_unit_construction(
        &mut self,
        worker: HandleId,
        kind: i32,
        point: [f32; 2],
    ) -> Result<ConstructionPreview, Error> {
        Ok(self
            .prepare_construction_request(worker, kind, point)?
            .map_or(ConstructionPreview::Blocked, |prepared| {
                ConstructionPreview::Allowed {
                    position: prepared.request.position,
                }
            }))
    }

    fn construction_preview_placement(
        &mut self,
        worker: HandleId,
        kind: i32,
        point: [f32; 2],
    ) -> Result<ConstructionPreview, Error> {
        if !self
            .unit_build_options(worker)?
            .iter()
            .any(|option| option.kind == kind && option.unavailable.is_none())
        {
            return Ok(ConstructionPreview::Blocked);
        }
        if self.construction_worker_style(worker)?.is_none() {
            return Err(self.construction_error("worker construction style is not admitted"));
        }
        self.construction_facing()?;
        self.construction_placement(worker, kind, point)
    }

    fn construction_placement(
        &mut self,
        worker: HandleId,
        kind: i32,
        point: [f32; 2],
    ) -> Result<ConstructionPreview, Error> {
        let definition = self
            .unit_catalog()?
            .resolve(kind.to_be_bytes())
            .map_err(|why| self.construction_error(format!("construction catalog: {why:?}")))?;
        if super::unit_positions::geometry(&definition)
            .map_err(|why| self.construction_error(why))?
            .radius
            .is_some()
        {
            return Err(self.construction_error("mobile structure construction is not admitted"));
        }
        let path = super::unit_positions::text(
            &definition,
            pcx_objects::editor::SlkId::UnitData,
            "pathTex",
        )
        .map_err(|why| self.construction_error(why))?;
        let mask = |key| -> Result<u8, Error> {
            let value = super::unit_positions::text(
                &definition,
                pcx_objects::editor::SlkId::UnitBalance,
                key,
            )
            .map_err(|why| self.construction_error(why))?;
            let mut mask = 0;
            for token in value.split(',').map(str::trim) {
                mask |= match token {
                    "" | "_" | "-" => 0,
                    // WPM byte flag identity, not a building's authored requirement.
                    "unbuildable" => 0x08,
                    "blighted" => 0x20,
                    _ => {
                        return Err(self.construction_error(format!(
                            "unsupported {key} pathing token {token}"
                        )));
                    }
                };
            }
            Ok(mask)
        };
        let water = super::unit_positions::field(
            &definition,
            pcx_objects::editor::SlkId::UnitData,
            "requireWaterRadius",
            &[
                pcx_objects::editor::FieldKind::Real,
                pcx_objects::editor::FieldKind::Unreal,
                pcx_objects::editor::FieldKind::Int,
            ],
        )
        .map_err(|why| self.construction_error(why))?;
        let water = match water {
            pcx_sim::world::FieldValue::Cell(value) => value.parse::<f32>().ok(),
            pcx_sim::world::FieldValue::Override(
                pcx_objects::Value::Real(value) | pcx_objects::Value::Unreal(value),
            ) => Some(*value),
            pcx_sim::world::FieldValue::Override(pcx_objects::Value::Int(value)) => {
                Some(*value as i32 as f32)
            }
            _ => None,
        }
        .filter(|value| value.is_finite() && *value >= 0.)
        .ok_or_else(|| self.construction_error("invalid construction water radius"))?;
        if water != 0. {
            return Err(self.construction_error("shoreline construction is not admitted"));
        }
        let prevent = mask("preventPlace")?;
        let require = mask("requirePlace")?;
        let face = self.construction_facing()?;
        let now = self.timer_game_time();
        let blight = self.initial_blight.as_ref().zip(now);
        let placement = self.unit_placement.as_mut().ok_or_else(|| {
            self.inner.error(
                "construction",
                Failure::UnitActivity("construction placement not admitted".into()),
            )
        })?;
        let position = if (prevent | require) & 0x20 != 0 {
            placement.construction_position_live(
                (Some(worker), blight),
                point,
                face,
                path,
                prevent,
                require,
            )
        } else {
            placement.construction_position(Some(worker), point, face, path, prevent, require)
        }
        .map_err(|why| {
            self.inner
                .error("construction", Failure::UnitActivity(why.to_string()))
        })?;
        Ok(position.map_or(ConstructionPreview::Blocked, |position| {
            ConstructionPreview::Allowed { position }
        }))
    }

    pub fn construction_request_revision(&self, worker: HandleId) -> Result<u64, Error> {
        Ok(self.executed_unit(worker)?.construction_revision)
    }
    pub fn unit_construction(&self, site: HandleId) -> Result<Option<UnitConstruction>, Error> {
        let record = self.executed_unit(site)?;
        let Some(state) = &record.construction else {
            return Ok(None);
        };
        if let Some(fault) = &state.fault {
            return Err(self.construction_error(fault.clone()));
        }
        Ok(Some(UnitConstruction {
            worker: state.worker,
            elapsed: state.elapsed,
            duration: state.duration,
        }))
    }
    pub(super) fn construction_route_revision(
        &self,
        worker: HandleId,
        goal: [f32; 2],
        reach: f32,
    ) -> Result<Option<u64>, Error> {
        let record = self.executed_unit(worker)?;
        Ok(record
            .construction_request
            .as_ref()
            .filter(|request| request.position == goal && request.reach == reach)
            .map(|_| record.construction_revision))
    }

    /// Sorted workers that have a positioned construction site, one scan for the whole roster.
    /// A worker is in the list exactly when `unit_construction_order` finds the site by its
    /// worker, which is the order it reports for a unit without a construction request.
    pub(super) fn construction_site_workers(&self) -> Vec<HandleId> {
        let mut workers: Vec<HandleId> = self
            .executed_units()
            .filter(|(_, record)| record.position.is_some())
            .filter_map(|(_, record)| record.construction.as_ref())
            .flat_map(|state| {
                state
                    .worker
                    .into_iter()
                    .chain(state.assistants.iter().map(|a| a.worker))
            })
            .collect();
        workers.sort_unstable();
        workers
    }

    pub fn unit_construction_order(
        &self,
        worker: HandleId,
    ) -> Result<Option<ConstructionOrder>, Error> {
        let revision = self.construction_request_revision(worker)?;
        if let Some(request) = &self.executed_unit(worker)?.construction_request {
            return Ok(Some(ConstructionOrder {
                revision,
                kind: request.kind,
                position: request.position,
                site: request.site,
            }));
        }
        Ok(self.executed_units().find_map(|(site, record)| {
            let state = record.construction.as_ref()?;
            (state.worker == Some(worker) || state.assistants.iter().any(|a| a.worker == worker))
                .then_some(ConstructionOrder {
                    revision,
                    kind: i32::from_be_bytes(record.definition.rawcode),
                    position: record.position?,
                    site: Some(site),
                })
        }))
    }

    fn construction_reach(
        &self,
        worker: HandleId,
        definition: &pcx_sim::world::Definition,
    ) -> Result<f32, Error> {
        let target_radius = Self::catalog_collision_radius(definition)
            .map_err(|why| self.construction_error(why))?;
        let radius = self.unit_collision_radius(worker, "construction")?;
        let path = super::unit_positions::text(
            definition,
            pcx_objects::editor::SlkId::UnitData,
            "pathTex",
        )
        .map_err(|why| self.construction_error(why))?;
        // shortcut: source footprint/collision touching on its grid; qualify native approach geometry separately.
        self.unit_placement
            .as_ref()
            .ok_or_else(|| self.construction_error("construction grid missing"))?
            .construction_reach(path, target_radius, radius)
            .map_err(|why| self.construction_error(why.to_string()))
    }

    pub(super) fn autocast_construction_action(
        &self,
        worker: HandleId,
        site: HandleId,
    ) -> Result<AutocastConstructionAction, Error> {
        let target = self.executed_unit(site)?;
        let Some(state) = target.construction.as_ref() else {
            return Ok(AutocastConstructionAction::Skip);
        };
        let caster = self.executed_unit(worker)?;
        if state.canceled
            || state.initial_pending
            || state.autonomous
            || state.worker == Some(worker)
            || state.assistants.iter().any(|a| a.worker == worker)
            || target.owner != caster.owner
            || target.vitals.is_none_or(|v| v.life <= 0.0)
            || self
                .unit_construction_order(worker)
                .ok()
                .flatten()
                .is_some()
        {
            return Ok(AutocastConstructionAction::Skip);
        }
        if self.construction_rules().is_ok()
            && self.human_construction_worker(worker).ok() == Some(true)
        {
            Ok(AutocastConstructionAction::Enroll)
        } else {
            Ok(AutocastConstructionAction::Unsupported)
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_construction_site(
        &mut self,
        site: HandleId,
        worker: Option<HandleId>,
        canceled: bool,
        autonomous: bool,
        initial_pending: bool,
    ) {
        if let Ok(Entry::Unit { record }) = self.inner.entry_mut(site) {
            record.construction = Some(Site {
                worker,
                assistants: Vec::new(),
                assistant_rate: 0.0,
                assistant_period: [None, None],
                assistant_next: [None, None],
                duration: 10.0,
                elapsed: 0.0,
                through: 0.0,
                gold: 0,
                lumber: 0,
                initial_pending,
                canceled,
                autonomous,
                last_life: 50.0,
                damaged: false,
                fault: None,
                linked_mine: None,
            });
        }
    }

    pub(super) fn resume_unit_construction(
        &mut self,
        worker: HandleId,
        site: HandleId,
    ) -> Result<bool, Error> {
        let target = self.executed_unit(site)?;
        let Some(state) = target.construction.clone() else {
            return Ok(false);
        };
        if state.canceled
            || state.initial_pending
            || state.autonomous
            || state
                .assistants
                .iter()
                .any(|assistant| assistant.worker == worker)
            || target.vitals.is_none_or(|vitals| vitals.life <= 0.)
        {
            return Ok(false);
        }
        let record = self.executed_unit(worker)?;
        if record.owner != target.owner
            || self.unit_construction_order(worker)?.is_some()
            || record.paused_since.is_some()
            || record.vitals.is_none_or(|vitals| vitals.life <= 0.)
        {
            return Ok(false);
        }
        self.require_human_construction_worker(worker)?;
        let kind = i32::from_be_bytes(target.definition.rawcode);
        if state.worker.is_some() {
            if self.construction_assistant(worker, site)?.is_none() {
                return Ok(false);
            }
        } else if !self.construction_worker_builds(worker, kind)? {
            return Ok(false);
        }
        let owner = record.owner;
        let revision = record
            .construction_revision
            .checked_add(1)
            .ok_or_else(|| self.construction_error("construction revision overflow"))?;
        let position = target
            .position
            .ok_or_else(|| self.construction_error("construction position missing"))?;
        let reach = self.construction_reach(worker, &target.definition)?;
        let Some(steer) =
            self.prepare_steer_unit_in_range(worker, Some(position), reach, "construction")?
        else {
            return Ok(false);
        };
        self.reserve_steer_commits(1, "construction")?;
        self.commit_steer_unit(worker, steer, "construction")?;
        if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
            record.construction_revision = revision;
            record.construction_request = Some(Request {
                owner,
                kind,
                position,
                gold: 0,
                lumber: 0,
                duration: state.duration as i32,
                reach,
                site: Some(site),
                autonomous: false,
                linked_mine: None,
            });
        }
        self.unit_ordered(worker);
        self.clear_combat_target(worker);
        Ok(true)
    }

    fn construction_worker_builds(&self, worker: HandleId, kind: i32) -> Result<bool, Error> {
        let definition = &self.executed_unit(worker)?.definition;
        if !definition.fields.values().any(|field| field.metadata.as_ref().is_some_and(|metadata| {
            matches!(&metadata.source, pcx_objects::editor::FieldSource::Profile { key, .. } if key.eq_ignore_ascii_case("Builds"))
        })) {
            return Ok(false);
        }
        let builds = super::unit_training::profile(definition, "Builds", "unitList")
            .map_err(|why| self.construction_error(why))?;
        Ok(builds
            .split(',')
            .any(|token| token.trim().as_bytes() == kind.to_be_bytes()))
    }

    fn construction_assistant(
        &self,
        worker: HandleId,
        site: HandleId,
    ) -> Result<Option<Assistant>, Error> {
        let record = self.executed_unit(worker)?;
        let Some(abilities) = &record.abilities else {
            return Ok(None);
        };
        let class = self.construction_rules()?.repair_ability;
        let mut found = None;
        for (ability, rank) in abilities.levels() {
            if self
                .ability_data_text(ability, "code")
                .map_err(|why| self.construction_error(why))?
                .as_bytes()
                != class
            {
                continue;
            }
            if found.is_some() {
                return Err(
                    self.construction_error("multiple repair abilities on construction assistant")
                );
            }
            let number = |field| -> Result<f32, Error> {
                let text = self
                    .unit_ability_level_cell(
                        ability,
                        field,
                        rank,
                        pcx_objects::editor::FieldKind::Unreal,
                    )
                    .map_err(|why| self.construction_error(why))?;
                let value: f32 = text
                    .parse()
                    .map_err(|_| self.construction_error(format!("repair {field} is not real")))?;
                if !value.is_finite() || value < 0. {
                    return Err(self.construction_error(format!(
                        "repair {field} must be finite and nonnegative"
                    )));
                }
                Ok(value)
            };
            let ratio = number("DataC")?;
            let rate = number("DataD")?;
            let target = self.executed_unit(site)?;
            let cost = ["goldcost", "lumbercost"].map(|field| {
                let amount = crate::player_unit_cost::amount(&target.definition, field)
                    .map_err(|why| self.construction_error(why))?;
                let amount = self
                    .numeric
                    .as_ref()
                    .ok_or_else(|| self.construction_error("construction numeric policy"))?
                    .integer(amount)
                    .map_err(|why| self.construction_error(why.to_string()))?;
                self.construction_math(BinOp::Mul, amount, ratio)
            });
            let [gold, lumber] = cost;
            found = Some(Assistant {
                worker,
                ability,
                rank,
                rate,
                cost: [gold?, lumber?],
            });
        }
        Ok(found)
    }

    fn worker_lists_build(&self, worker: HandleId, kind: [u8; 4]) -> Result<bool, Error> {
        let definition = &self.executed_unit(worker)?.definition;
        let has_builds = definition.fields.values().any(|field| {
            field.metadata.as_ref().is_some_and(|metadata| {
                matches!(
                    &metadata.source,
                    pcx_objects::editor::FieldSource::Profile { key, .. }
                        if key.eq_ignore_ascii_case("Builds")
                )
            })
        });
        if !has_builds {
            return Ok(false);
        }
        let builds = super::unit_training::profile(definition, "Builds", "unitList")
            .map_err(|why| self.construction_error(why))?;
        let mut found = false;
        for token in builds.split(',').map(str::trim) {
            if matches!(token, "" | "_" | "-") {
                continue;
            }
            if token.len() != 4 || !token.as_bytes().iter().all(u8::is_ascii_graphic) {
                return Err(self.construction_error("malformed Builds rawcode"));
            }
            found |= token.as_bytes() == kind;
        }
        Ok(found)
    }

    fn refresh_construction_assistants(
        &self,
        state: &mut Site,
        now: f64,
        reconfigure: bool,
    ) -> Result<(), Error> {
        let mut rate = 0.;
        let mut cost = [0.; 2];
        for assistant in &state.assistants {
            rate = self.construction_math(BinOp::Add, rate, assistant.rate)?;
            for (total, contribution) in cost.iter_mut().zip(assistant.cost) {
                *total = self.construction_math(BinOp::Add, *total, contribution)?;
            }
        }
        let speed = self.construction_math(BinOp::Add, 1., rate)?;
        let duration = self.construction_math(BinOp::Div, state.duration as f32, speed)?;
        let horizon = if reconfigure && cost.iter().any(|cost| *cost > 0.) {
            let rules = self.construction_rules()?;
            let numeric = self.numeric.as_ref().expect("construction math checked");
            let horizon = numeric
                .integer(rules.assistant_reconfigure_horizon)
                .map_err(|why| self.construction_error(why))?;
            if !horizon.is_finite() || horizon <= 0. {
                return Err(self.construction_error("invalid assistant reconfiguration horizon"));
            }
            f64::from(horizon)
        } else {
            0.
        };
        for (i, cost) in cost.into_iter().enumerate() {
            state.assistant_period[i] = if cost > 0. {
                let quantum = self
                    .numeric
                    .as_ref()
                    .ok_or_else(|| self.construction_error("construction numeric policy"))?
                    .integer(self.construction_rules()?.assistant_debit)
                    .map_err(|why| self.construction_error(why.to_string()))?;
                let period = f64::from(self.construction_math(
                    BinOp::Mul,
                    self.construction_math(BinOp::Div, duration, cost)?,
                    quantum,
                )?);
                if period <= 0. || now + period <= now {
                    return Err(self
                        .construction_error("assistant cost interval does not advance the clock"));
                }
                Some(period)
            } else {
                None
            };
            state.assistant_next[i] = state.assistant_period[i].map(|_| {
                state.assistant_next[i]
                    .filter(|at| !reconfigure || *at - now <= horizon)
                    .unwrap_or(now)
            });
        }
        state.assistant_rate = rate;
        Ok(())
    }

    fn require_construction_membership_frontier(
        &self,
        site: HandleId,
        now: f64,
        incoming_paid: bool,
    ) -> Result<(), Error> {
        let state = self
            .executed_unit(site)?
            .construction
            .as_ref()
            .expect("checked construction site");
        let paid = incoming_paid
            || state
                .assistants
                .iter()
                .any(|a| a.cost.iter().any(|cost| *cost > 0.));
        if paid && state.through != now {
            return Err(self.construction_error(
                "paid construction membership requires the current mandatory activity frontier",
            ));
        }
        Ok(())
    }

    fn construction_assistant_eligible(
        &self,
        assistant: &Assistant,
        owner: HandleId,
        bank: [i32; 2],
        quantum: i32,
    ) -> Result<bool, Error> {
        let worker = self.executed_unit(assistant.worker)?;
        let rank = worker
            .abilities
            .as_ref()
            .map_or(0, |a| a.level(assistant.ability));
        if worker.owner != owner
            || worker.vitals.is_none_or(|v| v.life <= 0.)
            || worker.combat.as_ref().is_some_and(|c| c.dead)
            || rank == 0
            || assistant
                .cost
                .iter()
                .zip(bank)
                .any(|(cost, bank)| *cost > 0. && bank < quantum)
        {
            return Ok(false);
        }
        if rank != assistant.rank || worker.paused_since.is_some() {
            return Err(self.construction_error(
                "paused or rank-changing construction assistants are not qualified",
            ));
        }
        Ok(true)
    }

    fn prepare_construction_membership(
        &mut self,
        site: HandleId,
        state: Site,
        now: f64,
        reconfigure: bool,
        prior: Option<&super::players::TrainingDebit>,
    ) -> Result<PreparedConstructionMembership, Error> {
        self.prepare_construction_projection(site, state, now, reconfigure, false, prior)
    }

    fn prepare_construction_projection(
        &mut self,
        site: HandleId,
        mut state: Site,
        now: f64,
        reconfigure: bool,
        project_work: bool,
        prior: Option<&super::players::TrainingDebit>,
    ) -> Result<PreparedConstructionMembership, Error> {
        if !now.is_finite() || now < state.through || self.timer_game_time() != Some(now) {
            return Err(
                self.construction_error("construction requires current monotonic game clock")
            );
        }
        if !project_work {
            self.require_construction_membership_frontier(
                site,
                now,
                state
                    .assistants
                    .iter()
                    .any(|a| a.cost.iter().any(|cost| *cost > 0.)),
            )?;
        }
        let record = self.executed_unit(site)?;
        let vitals = record
            .vitals
            .ok_or_else(|| self.construction_error("construction vitals not admitted"))?;
        if state.initial_pending || state.canceled {
            return Ok(PreparedConstructionMembership {
                site,
                state,
                debit: None,
                life: None,
            });
        }
        if state.elapsed >= state.duration {
            state.worker = None;
            state.assistants.clear();
            state.assistant_rate = 0.;
            state.assistant_period = [None; 2];
            state.assistant_next = [None; 2];
            state.damaged |= vitals.life < state.last_life;
            state.last_life = vitals.life;
            state.through = now;
            return Ok(PreparedConstructionMembership {
                site,
                state,
                debit: None,
                life: Some(vitals.life),
            });
        }
        let owner = record.owner;
        let paused = record.paused_since;
        let kind = i32::from_be_bytes(record.definition.rawcode);
        let mut delta = if project_work {
            now - state.through
        } else {
            0.
        };
        let previous_assistants = state.assistants.len();
        let mut bank = [0; 2];
        let quantum = self.construction_rules()?.assistant_debit;
        if quantum <= 0 {
            return Err(self.construction_error("assistant debit quantum must be positive"));
        }
        if !state.assistants.is_empty() {
            bank = self.construction_debit_bank(owner, prior)?;
            let mut retained = Vec::new();
            retained
                .try_reserve(state.assistants.len())
                .map_err(|_| self.construction_error("assistant capacity"))?;
            for assistant in state.assistants.drain(..) {
                if self.construction_assistant_eligible(&assistant, owner, bank, quantum)? {
                    retained.push(assistant);
                }
            }
            state.assistants = retained;
        }
        if let Some(worker) = state.worker {
            let worker = self.executed_unit(worker)?;
            if worker.owner != owner
                || worker.vitals.is_none_or(|v| v.life <= 0.)
                || worker.combat.as_ref().is_some_and(|c| c.dead)
            {
                state.worker = None;
                delta = 0.;
            } else if let Some(since) = worker.paused_since {
                delta = (since - state.through).clamp(0., delta);
            }
        }
        if project_work
            && state.worker.is_none()
            && !state.autonomous
            && !state.assistants.is_empty()
        {
            // Reclamation uses canonical unit order; native simultaneous reclamation ordering remains open.
            state.assistants.sort_by_key(|assistant| assistant.worker);
            let mut replacement = None;
            for (i, assistant) in state.assistants.iter().enumerate() {
                if self.construction_worker_builds(assistant.worker, kind)? {
                    replacement = Some(i);
                    break;
                }
            }
            if let Some(i) = replacement {
                state.worker = Some(state.assistants.remove(i).worker);
            } else {
                state.assistants.clear();
            }
        }
        let changed = state.assistants.len() != previous_assistants;
        self.refresh_construction_assistants(&mut state, now, changed || reconfigure)?;
        if state.worker.is_none() && !state.autonomous {
            delta = 0.;
        }
        if let Some(since) = paused {
            delta = delta.min((since - state.through).max(0.));
        }
        let remaining = state.duration - state.elapsed;
        let speed = f64::from(self.construction_math(BinOp::Add, 1., state.assistant_rate)?);
        let mut assisted = delta.min(remaining / speed);
        let mut funding_failed = false;
        for (i, available) in bank
            .map(|bank| (bank / quantum).max(0))
            .into_iter()
            .enumerate()
        {
            if let (Some(at), Some(period)) = (state.assistant_next[i], state.assistant_period[i]) {
                let unfunded = at + period * f64::from(available);
                if unfunded <= state.through + assisted {
                    assisted = (unfunded - state.through).clamp(0., assisted);
                    funding_failed = true;
                }
            }
        }
        let mut charges = [0; 2];
        for (i, available) in bank
            .map(|bank| (bank / quantum).max(0))
            .into_iter()
            .enumerate()
        {
            if let (Some(at), Some(period)) = (state.assistant_next[i], state.assistant_period[i])
                && at <= state.through + assisted
            {
                let count = (((state.through + assisted - at) / period).floor() + 1.)
                    .min(f64::from(available))
                    .max(0.) as i32;
                charges[i] = count
                    .checked_mul(quantum)
                    .ok_or_else(|| self.construction_error("assistant charge overflow"))?;
                let next = at + period * f64::from(count);
                if count > 0 && next <= at {
                    return Err(self.construction_error("assistant charging clock did not advance"));
                }
                state.assistant_next[i] = Some(next);
            }
        }
        let debit = if charges != [0, 0] {
            Some(
                self.prepare_construction_debit_after(owner, charges, prior)?
                    .ok_or_else(|| self.construction_error("assistant debit preflight changed"))?,
            )
        } else {
            None
        };
        if funding_failed {
            state.assistants.retain(|assistant| {
                assistant
                    .cost
                    .iter()
                    .enumerate()
                    .all(|(i, cost)| *cost == 0. || bank[i] - charges[i] >= quantum)
            });
            self.refresh_construction_assistants(&mut state, now, false)?;
        }
        let following_speed =
            f64::from(self.construction_math(BinOp::Add, 1., state.assistant_rate)?);
        delta = if !funding_failed && delta >= remaining / speed {
            remaining
        } else {
            (assisted * speed + (delta - assisted) * following_speed).min(remaining)
        };
        let life = if project_work {
            state.damaged |= vitals.life < state.last_life;
            let fraction = self.construction_rules()?.initial_life_fraction;
            // shortcut: source-duration interpolation; qualify native polling before sub-tick parity claims.
            let growth = self.construction_math(
                BinOp::Mul,
                vitals.max_life,
                self.construction_math(BinOp::Sub, 1., fraction)?,
            )?;
            let growth =
                self.construction_math(BinOp::Mul, growth, (delta / state.duration) as f32)?;
            let life = self
                .construction_math(BinOp::Add, vitals.life, growth)?
                .min(vitals.max_life);
            state.elapsed += delta;
            state.through = now;
            state.last_life = life;
            let complete = state.elapsed >= state.duration;
            let life = if complete && !state.damaged {
                vitals.max_life
            } else {
                life
            };
            Some(life)
        } else {
            None
        };
        Ok(PreparedConstructionMembership {
            site,
            state,
            debit,
            life,
        })
    }

    pub(super) fn commit_construction_membership(
        &mut self,
        prepared: PreparedConstructionMembership,
    ) {
        let Entry::Unit { record } = self
            .inner
            .entry_mut(prepared.site)
            .expect("prepared construction site")
        else {
            unreachable!("prepared construction site family")
        };
        if let Some(life) = prepared.life {
            record.vitals.as_mut().expect("prepared site vitals").life = life;
        }
        record.construction = Some(prepared.state);
        if let Some(debit) = prepared.debit {
            self.apply_resource_credit(debit);
        }
    }

    fn prepare_construction_request(
        &mut self,
        worker: HandleId,
        kind: i32,
        point: [f32; 2],
    ) -> Result<Option<PreparedBuild>, Error> {
        let ConstructionPreview::Allowed { position } =
            self.construction_preview_placement(worker, kind, point)?
        else {
            return Ok(None);
        };
        let record = self.executed_unit(worker)?;
        let owner = record.owner;
        let revision = record
            .construction_revision
            .checked_add(1)
            .ok_or_else(|| self.construction_error("construction revision overflow"))?;
        let definition = self
            .unit_catalog()?
            .resolve(kind.to_be_bytes())
            .map_err(|why| self.construction_error(format!("construction catalog: {why:?}")))?;
        let used = self
            .unit_food_amount(&definition, "fused")
            .map_err(|why| self.construction_error(why))?;
        if used != 0 {
            return Err(self.construction_error("construction food reservation is not qualified"));
        }
        self.unit_food_amount(&definition, "fmade")
            .map_err(|why| self.construction_error(why))?;
        let duration = self.ai_unit_amount(owner, kind, "bldtm")?;
        if duration <= 0 {
            return Err(self.construction_error("construction duration must be positive"));
        }
        let gold = self.ai_unit_amount(owner, kind, "goldcost")?;
        let lumber = self.ai_unit_amount(owner, kind, "lumbercost")?;
        let autonomous = self
            .construction_worker_style(worker)?
            .ok_or_else(|| self.construction_error("worker construction style is not admitted"))?
            .1;
        let reach = self.construction_reach(worker, &definition)?;
        let Some(steer) =
            self.prepare_steer_unit_in_range(worker, Some(position), reach, "construction")?
        else {
            return Ok(None);
        };
        Ok(Some(PreparedBuild {
            request: Request {
                owner,
                kind,
                position,
                gold,
                lumber,
                duration,
                reach,
                site: None,
                autonomous,
                linked_mine: None,
            },
            revision,
            steer,
        }))
    }

    pub(super) fn request_unit_construction(
        &mut self,
        worker: HandleId,
        kind: i32,
        point: [f32; 2],
    ) -> Result<bool, Error> {
        let Some(PreparedBuild {
            request,
            revision,
            steer,
        }) = self.prepare_construction_request(worker, kind, point)?
        else {
            return Ok(false);
        };
        self.reserve_steer_commits(1, "construction")?;
        let Some(debit) =
            self.prepare_training_debit(request.owner, request.gold, request.lumber, 0, 0)?
        else {
            return Ok(false);
        };
        self.commit_steer_unit(worker, steer, "construction")?;
        self.commit_training_debit(debit);
        if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
            record.construction_revision = revision;
            record.construction_request = Some(request);
        }
        self.unit_ordered(worker);
        self.clear_combat_target(worker);
        self.cancel_inventory_order(worker);
        Ok(true)
    }

    /// Target-order construction on an existing mine. The search candidate is not
    /// the build position: travel and the site use the mine's position.
    pub(crate) fn request_linked_mine_construction(
        &mut self,
        worker: HandleId,
        kind: i32,
        mine: HandleId,
    ) -> Result<bool, Error> {
        if self.unit_construction_order(worker)?.is_some() {
            return Err(self.construction_error(
                "linked mine construction refuses a worker with an admitted build order",
            ));
        }
        let (position, gold_now) = {
            let source = self.executed_unit(mine)?;
            if !source.shown || source.combat.as_ref().is_some_and(|state| state.dead) {
                return Err(self.construction_error("linked mine is not a shown living source"));
            }
            let position = source
                .position
                .ok_or_else(|| self.construction_error("linked mine position missing"))?;
            let gold_now = source
                .resource_amount
                .ok_or_else(|| self.construction_error("linked mine has no resource amount"))?;
            (position, gold_now)
        };
        let _ = gold_now;
        let record = self.executed_unit(worker)?;
        let owner = record.owner;
        let revision = record
            .construction_revision
            .checked_add(1)
            .ok_or_else(|| self.construction_error("construction revision overflow"))?;
        let definition = self
            .unit_catalog()?
            .resolve(kind.to_be_bytes())
            .map_err(|why| self.construction_error(format!("construction catalog: {why:?}")))?;
        let used = self
            .unit_food_amount(&definition, "fused")
            .map_err(|why| self.construction_error(why))?;
        if used != 0 {
            return Err(self.construction_error("construction food reservation is not qualified"));
        }
        self.unit_food_amount(&definition, "fmade")
            .map_err(|why| self.construction_error(why))?;
        let duration = self.ai_unit_amount(owner, kind, "bldtm")?;
        if duration <= 0 {
            return Err(self.construction_error("construction duration must be positive"));
        }
        let gold = self.ai_unit_amount(owner, kind, "goldcost")?;
        let lumber = self.ai_unit_amount(owner, kind, "lumbercost")?;
        let autonomous = self
            .construction_worker_style(worker)?
            .ok_or_else(|| self.construction_error("worker construction style is not admitted"))?
            .1;
        let reach = self.construction_reach(worker, &definition)?;
        let Some(steer) =
            self.prepare_steer_unit_in_range(worker, Some(position), reach, "construction")?
        else {
            return Ok(false);
        };
        self.reserve_steer_commits(1, "construction")?;
        let Some(debit) = self.prepare_training_debit(owner, gold, lumber, 0, 0)? else {
            return Ok(false);
        };
        self.commit_steer_unit(worker, steer, "construction")?;
        self.commit_training_debit(debit);
        if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
            record.construction_revision = revision;
            record.construction_request = Some(Request {
                owner,
                kind,
                position,
                gold,
                lumber,
                duration,
                reach,
                site: None,
                autonomous,
                linked_mine: Some(mine),
            });
        }
        self.unit_ordered(worker);
        self.clear_combat_target(worker);
        self.cancel_inventory_order(worker);
        Ok(true)
    }

    pub(super) fn pending_construction_count(
        &self,
        owner: HandleId,
        kind: i32,
    ) -> Result<i32, Error> {
        self.executed_units()
            .filter(|(_, record)| {
                record.construction_request.as_ref().is_some_and(|request| {
                    request.owner == owner && request.kind == kind && request.site.is_none()
                })
            })
            .try_fold(0i32, |count, _| {
                count
                    .checked_add(1)
                    .ok_or_else(|| self.construction_error("pending construction count overflow"))
            })
    }

    pub(super) fn construction_current_order(
        &self,
        worker: HandleId,
    ) -> Result<Option<i32>, Error> {
        let Some(order) = self.unit_construction_order(worker)? else {
            return Ok(None);
        };
        if order.site.is_none() {
            return Ok(Some(order.kind));
        }
        self.order_registry
            .as_ref()
            .and_then(|registry| registry.id("repair"))
            .map(Some)
            .ok_or_else(|| self.construction_error("source repair order not admitted"))
    }

    /// Completion and assistant debit boundaries share the mandatory world scheduler.
    pub(crate) fn next_construction_completion(&self, until: f64) -> Option<f64> {
        self.executed_units()
            .filter_map(|(_, record)| {
                let site = record.construction.as_ref()?;
                let worker_ready = if site.autonomous {
                    true
                } else {
                    let worker = self
                        .executed_unit(
                            site.worker
                                .or_else(|| site.assistants.first().map(|a| a.worker))?,
                        )
                        .ok()?;
                    worker.owner == record.owner
                        && worker.paused_since.is_none()
                        && worker.combat.as_ref().is_none_or(|state| !state.dead)
                };
                let speed = f64::from(
                    self.construction_math(BinOp::Add, 1., site.assistant_rate)
                        .ok()?,
                );
                (!site.initial_pending
                    && !site.canceled
                    && record.vitals.is_some_and(|vitals| vitals.life > 0.)
                    && record.combat.as_ref().is_none_or(|state| !state.dead)
                    && record.paused_since.is_none()
                    && worker_ready)
                    .then(|| {
                        let span = (site.duration - site.elapsed) / speed;
                        let mut complete = site.through + span;
                        // Round outward so projection can consume even a sub-ULP remainder.
                        if complete - site.through < span {
                            complete = complete.next_up();
                        }
                        site.assistant_next
                            .into_iter()
                            .flatten()
                            .fold(complete, f64::min)
                            .max(self.timer_game_time().expect("construction clock"))
                    })
            })
            .filter(|at| *at <= until)
            .min_by(f64::total_cmp)
    }

    pub(super) fn construction_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        if matches!(name, "IssueTargetOrder" | "IssueTargetOrderById")
            && let [Value::Handle(worker), order, Value::Handle(site)] = args
            && let Some(repair) = self.order_registry.as_ref().and_then(|r| r.id("repair"))
            && let Some(order) = match order {
                Value::Int(id) if name == "IssueTargetOrderById" => Some(*id),
                Value::Str(order) if name == "IssueTargetOrder" => {
                    self.order_registry.as_ref().and_then(|r| r.id(order))
                }
                _ => None,
            }
            && order == repair
            && self
                .executed_unit(*site)
                .ok()
                .is_some_and(|u| u.construction.is_some())
        {
            return Some((|| {
                Self::contract(
                    &self.inner,
                    name,
                    &[
                        "unit",
                        if name == "IssueTargetOrder" {
                            "string"
                        } else {
                            "integer"
                        },
                        "widget",
                    ],
                    "boolean",
                    false,
                    None,
                )?;
                if self
                    .inner
                    .program
                    .natives()
                    .get(name)
                    .expect("checked native")
                    .source
                    != self.unit_declaration()?.0
                {
                    return Err(self.inner.error(name, Failure::Source));
                }
                self.resume_unit_construction(*worker, *site)
                    .map(Value::Bool)
            })());
        }
        // `IssueTargetOrderById(worker, rawcode, mine)` issues linked-mine
        // construction (e.g. `Blizzard.j`'s `IssueHauntOrderAtLocBJ` passes
        // `'ugol'`). Match only resource structures resolved from the catalog.
        if name == "IssueTargetOrderById"
            && let [Value::Handle(worker), Value::Int(kind), target] = args
            && kind.to_be_bytes().iter().all(u8::is_ascii_graphic)
            && let Some(definition) = self
                .unit_catalog()
                .ok()
                .and_then(|catalog| catalog.resolve(kind.to_be_bytes()).ok())
            && matches!(super::unit_types::structure(&definition), Ok(true))
            && matches!(
                super::unit_positions::text(
                    &definition,
                    pcx_objects::editor::SlkId::UnitData,
                    "buffType",
                ),
                Ok(buff) if buff.trim() == "resource"
            )
        {
            return Some((|| {
                Self::contract(
                    &self.inner,
                    name,
                    &["unit", "integer", "widget"],
                    "boolean",
                    false,
                    None,
                )?;
                if self
                    .inner
                    .program
                    .natives()
                    .get(name)
                    .expect("checked native")
                    .source
                    != self.unit_declaration()?.0
                {
                    return Err(self.inner.error(name, Failure::Source));
                }
                let Value::Handle(mine) = *target else {
                    return Ok(Value::Bool(false));
                };
                let Some(worker_record) = self.live(*worker) else {
                    return Ok(Value::Bool(false));
                };
                let owner = worker_record.owner;
                if !worker_record.shown
                    || worker_record.paused_since.is_some()
                    || worker_record.combat.as_ref().is_some_and(|c| c.dead)
                    || worker_record.vitals.is_some_and(|v| v.life <= 0.)
                {
                    return Ok(Value::Bool(false));
                }
                if !self.worker_lists_build(*worker, kind.to_be_bytes())? {
                    return Ok(Value::Bool(false));
                }
                let Some(mine_record) = self.live(mine) else {
                    return Ok(Value::Bool(false));
                };
                if !mine_record.shown
                    || mine_record.combat.as_ref().is_some_and(|c| c.dead)
                    || mine_record.resource_amount.is_none()
                    || !super::unit_creation::lists_admitted_alias(&mine_record.definition, "Agld")
                {
                    return Ok(Value::Bool(false));
                }
                if !self.training_prerequisites_met(&definition, owner)?
                    || !self.training_limit_allows(owner, *kind)?
                {
                    return Ok(Value::Bool(false));
                }
                self.request_linked_mine_construction(*worker, *kind, mine)
                    .map(Value::Bool)
            })());
        }
        if !matches!(name, "IssuePointOrderById" | "IssueBuildOrderById") {
            return None;
        }
        let [
            Value::Handle(worker),
            Value::Int(kind),
            Value::Real(x),
            Value::Real(y),
        ] = args
        else {
            return None;
        };
        if !kind.to_be_bytes().iter().all(u8::is_ascii_graphic) {
            return None;
        }
        // `IssueBuildOrderById` is the same build request under its own name (a build order's
        // id is the building's rawcode) and reports whether the request was accepted.
        let build = name == "IssueBuildOrderById";
        Some((|| {
            Self::contract(
                &self.inner,
                name,
                &["unit", "integer", "real", "real"],
                "boolean",
                false,
                None,
            )?;
            let declaration = self
                .inner
                .program
                .natives()
                .get(name)
                .expect("checked native");
            if declaration.source != self.unit_declaration()?.0 {
                return Err(self.inner.error(name, Failure::Source));
            }
            let accepted = self.request_unit_construction(*worker, *kind, [*x, *y])?;
            Ok(Value::Bool(build && accepted))
        })())
    }

    pub(super) fn advance_construction(&mut self, now: f64, work: &mut usize) -> Result<(), Error> {
        let sites: Vec<_> = self
            .executed_units()
            .filter_map(|(unit, record)| record.construction.as_ref().map(|_| unit))
            .collect();
        let requests: Vec<_> = self
            .executed_units()
            .filter_map(|(worker, record)| {
                record
                    .construction_request
                    .clone()
                    .map(|request| (worker, request))
            })
            .collect();
        let count = sites
            .len()
            .checked_add(requests.len())
            .ok_or_else(|| self.construction_error("construction work overflow"))?;
        let count = sites.iter().try_fold(count, |count, site| {
            count
                .checked_add(
                    self.executed_unit(*site)?
                        .construction
                        .as_ref()
                        .expect("site")
                        .assistants
                        .len(),
                )
                .ok_or_else(|| self.construction_error("construction assistant work overflow"))
        })?;
        *work = work
            .checked_sub(count)
            .ok_or_else(|| self.construction_error("construction work budget"))?;
        for site in sites {
            self.advance_unit_construction(site, now)?;
        }
        for (worker, request) in requests {
            if request.site.is_none() && request.linked_mine.is_none() {
                let placement = self.construction_placement(worker, request.kind, request.position);
                if !matches!(placement?, ConstructionPreview::Allowed { position } if position == request.position)
                {
                    self.cancel_construction_request(worker)?;
                    self.steer_unit(worker, None, "construction placement invalidated")?;
                    continue;
                }
            }
            let record = self.executed_unit(worker)?;
            if record.paused_since.is_some()
                || record.combat.as_ref().is_some_and(|state| state.dead)
            {
                continue;
            }
            let Some(position) = record.position else {
                continue;
            };
            if ((position[0] - request.position[0]).powi(2)
                + (position[1] - request.position[1]).powi(2))
            .sqrt()
                > request.reach
            {
                continue;
            }
            self.steer_unit(worker, None, "construction arrival")?;
            if let Some(site) = request.site {
                self.set_construction_worker(site, Some(worker))?;
                if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
                    record.construction_request = None;
                }
            } else {
                // Recheck the same placement after travel; a changed site aborts the reserved request.
                // A linked mine occupies its own cell until construction start hides it.
                let preview_ok = request.linked_mine.is_some()
                    || matches!(
                        self.construction_placement(worker, request.kind, request.position)?,
                        ConstructionPreview::Allowed { position } if position == request.position
                    );
                if !preview_ok
                    || self
                        .begin_unit_construction(worker, request.kind, request.position)?
                        .is_none()
                {
                    self.cancel_construction_request(worker)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn interrupt_prepared_construction(
        &mut self,
        unit: HandleId,
        prepared: Option<PreparedConstructionMembership>,
    ) -> Result<(), Error> {
        self.cancel_construction_request(unit)?;
        if let Some(prepared) = prepared {
            self.commit_construction_membership(prepared);
        }
        Ok(())
    }

    pub(super) fn interrupt_unit_construction(&mut self, unit: HandleId) -> Result<(), Error> {
        self.cancel_construction_request(unit)?;
        if let Some(site) = self
            .unit_construction_order(unit)?
            .and_then(|order| order.site)
        {
            self.detach_construction_worker(site, unit)?;
        }
        Ok(())
    }

    pub(super) fn require_construction_loss_frontier(&self, unit: HandleId) -> Result<(), Error> {
        if let Some(site) = self
            .unit_construction_order(unit)?
            .and_then(|order| order.site)
        {
            let now = self
                .timer_game_time()
                .ok_or_else(|| self.construction_error("construction clock"))?;
            self.require_construction_membership_frontier(site, now, false)?;
        }
        Ok(())
    }

    pub(super) fn prepare_internal_construction_loss(
        &mut self,
        unit: HandleId,
        prior: Option<&super::players::TrainingDebit>,
    ) -> Result<Option<PreparedConstructionMembership>, Error> {
        self.prepare_construction_loss_projected(unit, prior, true)
    }

    pub(super) fn prepare_construction_loss(
        &mut self,
        unit: HandleId,
        prior: Option<&super::players::TrainingDebit>,
    ) -> Result<Option<PreparedConstructionMembership>, Error> {
        self.prepare_construction_loss_projected(unit, prior, false)
    }

    fn prepare_construction_loss_projected(
        &mut self,
        unit: HandleId,
        prior: Option<&super::players::TrainingDebit>,
        project_work: bool,
    ) -> Result<Option<PreparedConstructionMembership>, Error> {
        let Some(site) = self
            .unit_construction_order(unit)?
            .and_then(|order| order.site)
        else {
            return Ok(None);
        };
        let Some(mut state) = self.executed_unit(site)?.construction.clone() else {
            return Ok(None);
        };
        let changed = state
            .assistants
            .iter()
            .any(|assistant| assistant.worker == unit);
        if state.worker == Some(unit) {
            state.worker = None;
        } else if changed {
            state
                .assistants
                .retain(|assistant| assistant.worker != unit);
        } else {
            return Ok(None);
        }
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.construction_error("construction clock"))?;
        let project_work = project_work && state.through < now;
        self.prepare_construction_projection(site, state, now, changed, project_work, prior)
            .map(Some)
    }

    pub(super) fn forget_construction_unit(
        &mut self,
        unit: HandleId,
        prepared: Option<PreparedConstructionMembership>,
    ) -> Result<(), Error> {
        // Pre-arrival loss releases the reservation; enrolled loss uses its already prepared resource plan.
        self.cancel_construction_request(unit)?;
        if let Some(prepared) = prepared {
            self.commit_construction_membership(prepared);
        }
        let workers: Vec<_> = self
            .executed_units()
            .filter_map(|(worker, record)| {
                record
                    .construction_request
                    .as_ref()
                    .filter(|request| request.site == Some(unit))
                    .map(|_| worker)
            })
            .collect();
        for worker in workers {
            self.cancel_construction_request(worker)?;
            self.steer_unit(worker, None, "construction target retired")?;
        }
        if let Entry::Unit { record } = self.inner.entry_mut(unit)?
            && let Some(state) = &mut record.construction
        {
            state.worker = None;
            state.assistants.clear();
            state.assistant_rate = 0.;
            state.assistant_next = [None; 2];
            state.assistant_period = [None; 2];
        }
        Ok(())
    }

    /// Pre-arrival STOP returns the complete reserved cost and publishes no site event.
    pub(super) fn cancel_construction_request(&mut self, worker: HandleId) -> Result<bool, Error> {
        let Some(request) = self.executed_unit(worker)?.construction_request.clone() else {
            return Ok(false);
        };
        let credit = self
            .prepare_training_change(request.owner, [request.gold, request.lumber], 0, 0)?
            .ok_or_else(|| self.construction_error("reserved construction refund refused"))?;
        if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
            record.construction_request = None;
        }
        self.commit_training_debit(credit);
        Ok(true)
    }

    pub(super) fn hide_linked_mine(&mut self, mine: HandleId) -> Result<i32, Error> {
        let source = self.executed_unit(mine)?;
        if !source.shown || source.combat.as_ref().is_some_and(|state| state.dead) {
            return Err(self.construction_error("linked mine is not a shown living source"));
        }
        let gold = source
            .resource_amount
            .ok_or_else(|| self.construction_error("linked mine has no resource amount"))?;
        let prepared = self.prepare_unit_visibility(mine, false, "construction")?;
        self.commit_unit_visibility(mine, prepared, "construction")?;
        Ok(gold)
    }

    pub(super) fn show_linked_mine(&mut self, mine: HandleId) -> Result<(), Error> {
        let prepared = self.prepare_unit_visibility(mine, true, "construction")?;
        self.commit_unit_visibility(mine, prepared, "construction")?;
        Ok(())
    }

    /// Restores the original mine with its remaining gold when a linked-mine site dies
    /// (completed or under construction). Depleted teardown stays refused.
    pub(super) fn restore_linked_mine_on_death(&mut self, site: HandleId) -> Result<(), Error> {
        let record = self.executed_unit(site)?;
        let Some(mine) = record.linked_mine else {
            return Ok(());
        };
        let remaining = record.resource_amount.ok_or_else(|| {
            self.construction_error("linked construction site has no resource amount")
        })?;
        if remaining <= 0 {
            return Err(self.construction_error("haunted-mine depletion teardown is not qualified"));
        }
        let reveal = self.prepare_unit_visibility(mine, true, "construction")?;
        if self.executed_unit(mine)?.resource_amount.is_none() {
            return Err(self.construction_error("linked mine has no resource amount"));
        }
        if let Entry::Unit { record } = self.inner.entry_mut(mine)? {
            *record.resource_amount.as_mut().expect("checked") = remaining;
        } else {
            return Err(self.construction_error("linked mine is no longer a unit"));
        }
        self.commit_unit_visibility(mine, reveal, "construction")?;
        if let Entry::Unit { record } = self.inner.entry_mut(site)? {
            record.linked_mine = None;
            if let Some(state) = &mut record.construction {
                state.linked_mine = None;
            }
        }
        Ok(())
    }

    /// Engine arrival operation, not a public JASS order or proof of worker travel.
    pub(crate) fn begin_unit_construction(
        &mut self,
        worker: HandleId,
        kind: i32,
        position: [f32; 2],
    ) -> Result<Option<HandleId>, Error> {
        let record = self.executed_unit(worker)?;
        if record.construction.is_some()
            || record.paused_since.is_some()
            || record.combat.as_ref().is_some_and(|c| c.dead)
            || record.vitals.is_none_or(|v| v.life <= 0.)
        {
            return Ok(None);
        }
        let request = record.construction_request.clone();
        if request.is_none() && self.unit_construction_order(worker)?.is_some() {
            return Ok(None);
        }
        let owner = record.owner;
        if request
            .as_ref()
            .is_some_and(|request| request.owner != owner || request.kind != kind)
        {
            return Ok(None);
        }
        let face = self.construction_facing()?;
        let definition = self
            .unit_catalog()?
            .resolve(kind.to_be_bytes())
            .map_err(|e| self.construction_error(format!("construction catalog: {e:?}")))?;
        if !super::unit_types::structure(&definition).map_err(|e| self.construction_error(e))? {
            return Ok(None);
        }
        if !self.training_prerequisites_met(&definition, owner)?
            || (request.is_none() && !self.training_limit_allows(owner, kind)?)
        {
            return Ok(None);
        }
        let used = self
            .unit_food_amount(&definition, "fused")
            .map_err(|e| self.construction_error(e))?;
        self.unit_food_amount(&definition, "fmade")
            .map_err(|e| self.construction_error(e))?;
        if used != 0 {
            return Err(self.construction_error("construction food reservation is not qualified"));
        }
        let gold = request.as_ref().map_or_else(
            || self.ai_unit_amount(owner, kind, "goldcost"),
            |request| Ok(request.gold),
        )?;
        let lumber = request.as_ref().map_or_else(
            || self.ai_unit_amount(owner, kind, "lumbercost"),
            |request| Ok(request.lumber),
        )?;
        let duration = request.as_ref().map_or_else(
            || self.ai_unit_amount(owner, kind, "bldtm"),
            |request| Ok(request.duration),
        )?;
        if duration <= 0 {
            return Err(self.construction_error("construction duration must be positive"));
        }
        let fraction = self.construction_rules()?.initial_life_fraction;
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.construction_error("construction clock not admitted"))?;
        let revision = if request.is_some() {
            record.construction_revision
        } else {
            record
                .construction_revision
                .checked_add(1)
                .ok_or_else(|| self.construction_error("construction revision overflow"))?
        };
        let events = self.prepare_construction_events(None, owner, Phase::Start)?;
        let linked = request.as_ref().and_then(|request| request.linked_mine);
        let copied_gold = if let Some(mine) = linked {
            let source = self.executed_unit(mine)?;
            if !source.shown || source.combat.as_ref().is_some_and(|state| state.dead) {
                // The source was hidden or killed after the order. Arrival cancels
                // instead of aborting the script.
                return Ok(None);
            }
            Some(self.hide_linked_mine(mine)?)
        } else {
            None
        };
        let prepared = self.prepare_unit_creation(
            &[
                Value::Handle(owner),
                Value::Int(kind),
                Value::Real(position[0]),
                Value::Real(position[1]),
                Value::Real(face),
            ],
            None,
            super::unit_creation::Birth::Construction,
        );
        let mut prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                if let Some(mine) = linked {
                    self.show_linked_mine(mine)?;
                }
                return Err(error);
            }
        };
        if request.is_some() && prepared.record.position != Some(position) {
            if let Some(mine) = linked {
                self.show_linked_mine(mine)?;
            }
            return Err(self.construction_error(format!(
                "construction creation differs from prepared placement: kind={} linked={} requested={position:?} created={:?}",
                String::from_utf8_lossy(&kind.to_be_bytes()),
                linked.is_some(),
                prepared.record.position
            )));
        }
        if let Some(gold_now) = copied_gold {
            if prepared.record.resource_amount.is_none() {
                if let Some(mine) = linked {
                    self.show_linked_mine(mine)?;
                }
                return Err(
                    self.construction_error("linked construction site has no resource amount")
                );
            }
            prepared.record.resource_amount = Some(gold_now);
            prepared.record.linked_mine = linked;
        }
        let vitals = prepared
            .record
            .vitals
            .ok_or_else(|| self.construction_error("construction vitals not admitted"))?;
        self.construction_math(BinOp::Mul, vitals.max_life, fraction)?;
        let autonomous = request.as_ref().is_some_and(|request| request.autonomous);
        prepared.record.construction = Some(Site {
            worker: (!autonomous).then_some(worker),
            assistants: Vec::new(),
            assistant_rate: 0.,
            assistant_period: [None; 2],
            assistant_next: [None; 2],
            duration: f64::from(duration),
            elapsed: 0.,
            through: now,
            gold,
            lumber,
            initial_pending: true,
            canceled: false,
            autonomous,
            last_life: vitals.life,
            damaged: false,
            fault: None,
            linked_mine: request.as_ref().and_then(|request| request.linked_mine),
        });
        self.inner
            .arena
            .try_reserve(1)
            .map_err(|_| self.construction_error("construction arena capacity"))?;
        let [debit_gold, debit_lumber] = if request.is_some() {
            [0, 0]
        } else {
            [gold, lumber]
        };
        let Some(debit) =
            self.prepare_training_debit(owner, debit_gold, debit_lumber, 0, events.len())?
        else {
            if let Some(mine) = linked {
                self.show_linked_mine(mine)?;
            }
            return Ok(None);
        };
        let site = match self.commit_unit_creation(prepared) {
            Ok(site) => site,
            Err(error) => {
                if let Some(mine) = linked {
                    self.show_linked_mine(mine)?;
                }
                return Err(error);
            }
        };
        self.commit_training_debit(debit);
        self.ai_register_constructed_town(site, owner);
        #[cfg(feature = "test-fixtures")]
        if std::env::var_os("PCX_AI_PLACEMENT_TRACE").is_some() {
            eprintln!(
                "construction start: time={now} worker={worker:?} site={site:?} kind={:?} position={position:?} autonomous={autonomous}",
                kind.to_be_bytes()
            );
        }
        if let Entry::Unit { record } = self.inner.entry_mut(worker)? {
            record.construction_revision = revision;
            record.construction_request = None;
        }
        self.commit_construction_events(
            events,
            Context {
                site,
                phase: Phase::Start,
            },
        );
        self.settle_construction_event(Some(Context {
            site,
            phase: Phase::Start,
        }));
        Ok(Some(site))
    }

    fn completed_blight_growth(
        &self,
        site: HandleId,
        now: f64,
    ) -> Result<Option<(crate::terrain_blight::Growth, bool)>, Error> {
        use pcx_objects::editor::FieldKind;
        let Some(blight) = self.initial_blight.as_ref() else {
            return Ok(None);
        };
        let Some(rules) = blight.growth_rules.as_ref() else {
            return Err(
                self.construction_error(format!("blight growth rules unavailable for {site:?}"))
            );
        };
        let record = self.executed_unit(site)?;
        let Some(abilities) = &record.abilities else {
            return Err(self
                .construction_error(format!("blight source abilities unavailable for {site:?}")));
        };
        let mut result = None;
        for (alias, _) in abilities.levels() {
            let code = self
                .ability_data_text(alias, "code")
                .map_err(|why| self.construction_error(why))?;
            if code.as_bytes() != rules.ability_class {
                continue;
            }
            if result.is_some() {
                return Err(self.construction_error(format!("multiple blight effects on {site:?}")));
            }
            let number = |field| -> Result<f32, Error> {
                self.hero_ability_level_cell(alias, field, 1, FieldKind::Unreal)
                    .or_else(|_| self.hero_ability_level_cell(alias, field, 1, FieldKind::Int))
                    .map_err(|why| self.construction_error(why))?
                    .parse()
                    .map_err(|why| self.construction_error(format!("blight {field}: {why}")))
            };
            let removes_blight = number("DataB")? == 0.0;
            let point = record
                .position
                .ok_or_else(|| self.construction_error("blight source position unavailable"))?;
            let spec = crate::terrain_blight::GrowthSpec {
                spacing: rules.spacing,
                fine_spacing: rules.fine_spacing,
                interval: number("Dur")?.min(rules.interval_cap),
                increment: number("DataA")?,
                target: number("Area")?,
                tolerance: rules.tolerance,
            };
            #[cfg(feature = "test-fixtures")]
            if std::env::var_os("PCX_AI_PLACEMENT_TRACE").is_some() {
                eprintln!(
                    "blight growth: time={now} source={site:?} position={point:?} spec={spec:?}"
                );
            }
            result = Some((
                crate::terrain_blight::Growth::new(point, blight.growth_origin(), now, spec)
                    .map_err(|why| self.construction_error(why))?,
                removes_blight,
            ));
        }
        Ok(result)
    }

    pub(super) fn start_completed_blight_growth(
        &mut self,
        site: HandleId,
        now: f64,
    ) -> Result<(), Error> {
        if let Some((growth, removes_blight)) = self.completed_blight_growth(site, now)? {
            let owner = self.executed_unit(site)?.owner;
            let state = self.initial_blight.as_mut().expect("growth state checked");
            if removes_blight {
                state.add_unqualified_removal(site, owner, growth)
            } else {
                state.add_growth(site, owner, growth)
            }
            .map_err(|why| self.inner.error("construction", Failure::UnitActivity(why)))?;
        }
        Ok(())
    }

    /// Source-clock work projection; activity enrollment and interruption call this shared site.
    pub fn advance_unit_construction(&mut self, site: HandleId, now: f64) -> Result<(), Error> {
        let record = self.executed_unit(site)?;
        let Some(state) = record.construction.clone() else {
            return Ok(());
        };
        if let Some(fault) = &state.fault {
            return Err(self.construction_error(fault.clone()));
        }
        if state.initial_pending || state.canceled {
            return Ok(());
        }
        if !now.is_finite() || now < state.through || self.timer_game_time() != Some(now) {
            return Err(
                self.construction_error("construction requires current monotonic game clock")
            );
        }
        let vitals = record
            .vitals
            .ok_or_else(|| self.construction_error("construction vitals not admitted"))?;
        if vitals.life <= 0. || record.combat.as_ref().is_some_and(|c| c.dead) {
            if let Entry::Unit { record } = self.inner.entry_mut(site)?
                && let Some(state) = &mut record.construction
            {
                state.worker = None;
                state.assistants.clear();
                state.assistant_rate = 0.;
                state.assistant_next = [None; 2];
                state.assistant_period = [None; 2];
                state.through = now;
            }
            return Ok(());
        }
        let owner = record.owner;
        let prepared = self.prepare_construction_projection(site, state, now, false, true, None)?;
        let complete = prepared.state.elapsed >= prepared.state.duration;
        let events = if complete {
            self.prepare_construction_events(Some(site), owner, Phase::Finish)?
        } else {
            Vec::new()
        };
        if complete {
            self.start_completed_blight_growth(site, now)?;
        }
        self.commit_construction_membership(prepared);
        if complete {
            #[cfg(feature = "test-fixtures")]
            if std::env::var_os("PCX_AI_PLACEMENT_TRACE").is_some() {
                eprintln!("construction finish: time={now} site={site:?}");
            }
            let Entry::Unit { record } = self.inner.entry_mut(site).expect("prepared site") else {
                unreachable!()
            };
            record.construction = None;
            self.commit_construction_events(
                events,
                Context {
                    site,
                    phase: Phase::Finish,
                },
            );
        }
        Ok(())
    }

    fn detach_construction_worker(
        &mut self,
        site: HandleId,
        worker: HandleId,
    ) -> Result<bool, Error> {
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.construction_error("construction clock"))?;
        self.require_construction_membership_frontier(site, now, false)?;
        if self
            .executed_unit(site)?
            .construction
            .as_ref()
            .expect("checked site")
            .through
            != now
        {
            self.advance_unit_construction(site, now)?;
        }
        let Some(mut state) = self.executed_unit(site)?.construction.clone() else {
            return Ok(false);
        };
        let changed = state
            .assistants
            .iter()
            .any(|assistant| assistant.worker == worker);
        if state.worker == Some(worker) {
            state.worker = None;
        } else {
            state
                .assistants
                .retain(|assistant| assistant.worker != worker);
        }
        let prepared = self.prepare_construction_membership(site, state, now, changed, None)?;
        self.commit_construction_membership(prepared);
        Ok(true)
    }

    /// Enroll a primary or assistant on an existing paid site; None interrupts the primary.
    pub fn set_construction_worker(
        &mut self,
        site: HandleId,
        worker: Option<HandleId>,
    ) -> Result<bool, Error> {
        let target = self.executed_unit(site)?;
        let Some(state) = &target.construction else {
            return Ok(false);
        };
        if let Some(fault) = &state.fault {
            return Err(self.construction_error(fault.clone()));
        }
        if state.canceled
            || state.initial_pending
            || state.autonomous
            || target.vitals.is_none_or(|vitals| vitals.life <= 0.)
            || target.combat.as_ref().is_some_and(|combat| combat.dead)
        {
            return Ok(false);
        }
        let Some(worker) = worker else {
            return if let Some(worker) = state.worker {
                self.detach_construction_worker(site, worker)
            } else {
                Ok(true)
            };
        };
        let owner = target.owner;
        let record = self.executed_unit(worker)?;
        if record.owner != owner
            || record.construction.is_some()
            || record.vitals.is_none_or(|v| v.life <= 0.)
            || record.combat.as_ref().is_some_and(|combat| combat.dead)
            || self
                .unit_construction_order(worker)?
                .is_some_and(|order| order.site != Some(site))
        {
            return Ok(false);
        }
        if state.worker == Some(worker)
            || state
                .assistants
                .iter()
                .any(|assistant| assistant.worker == worker)
        {
            return Ok(true);
        }
        let assistant = if state.worker.is_some() {
            let Some(assistant) = self.construction_assistant(worker, site)? else {
                return Ok(false);
            };
            Some(assistant)
        } else {
            None
        };
        let now = self
            .timer_game_time()
            .ok_or_else(|| self.construction_error("construction clock"))?;
        let incoming_paid = assistant
            .as_ref()
            .is_some_and(|a| a.cost.iter().any(|cost| *cost > 0.));
        self.require_construction_membership_frontier(site, now, incoming_paid)?;
        if self
            .executed_unit(site)?
            .construction
            .as_ref()
            .expect("checked site")
            .through
            != now
        {
            self.advance_unit_construction(site, now)?;
        }
        let Some(mut state) = self.executed_unit(site)?.construction.clone() else {
            return Ok(false);
        };
        let changed = state.worker.is_some();
        if state.worker.is_some() {
            let Some(assistant) = assistant else {
                return Ok(false);
            };
            state
                .assistants
                .try_reserve(1)
                .map_err(|_| self.construction_error("assistant capacity"))?;
            state.assistants.push(assistant);
        } else {
            state.worker = Some(worker);
        }
        let prepared = self.prepare_construction_membership(site, state, now, changed, None)?;
        self.commit_construction_membership(prepared);
        Ok(true)
    }

    pub fn cancel_unit_construction(&mut self, site: HandleId) -> Result<bool, Error> {
        let record = match self.inner.entry(site)? {
            Entry::Unit { record } => record,
            Entry::RemovedUnit { .. } => return Ok(false),
            _ => return Err(self.construction_error("construction target requires a unit")),
        };
        let Some(state) = &record.construction else {
            return Ok(false);
        };
        if state.canceled {
            return Ok(false);
        }
        let vitals = record
            .vitals
            .ok_or_else(|| self.construction_error("construction vitals"))?;
        if vitals.life <= 0. || record.combat.as_ref().is_some_and(|combat| combat.dead) {
            return Ok(false);
        }
        if state.damaged || vitals.life < state.last_life {
            return Err(self.construction_error("damaged construction refunds are not qualified"));
        }
        if state.linked_mine.is_some() || record.linked_mine.is_some() {
            return Err(self
                .construction_error("haunted-mine cancellation event sequence is not qualified"));
        }
        let owner = record.owner;
        let rate = self.construction_rules()?.refund_rate;
        let numeric = self
            .numeric
            .as_ref()
            .ok_or_else(|| self.construction_error("construction numeric policy"))?;
        let refund = |cost| -> Result<i32, Error> {
            let cost = numeric
                .integer(cost)
                .map_err(|e| self.construction_error(e.to_string()))?;
            let amount = self.construction_math(BinOp::Mul, cost, rate)?;
            if amount < 0. || f64::from(amount) > f64::from(i32::MAX) {
                return Err(self.construction_error("construction refund integer class"));
            }
            Ok(amount.trunc() as i32)
        };
        let money = [refund(state.gold)?, refund(state.lumber)?];
        let events = self.prepare_construction_events(Some(site), owner, Phase::Cancel)?;
        let Some(credit) = self.prepare_training_change(owner, money, 0, events.len())? else {
            return Ok(false);
        };
        if let Entry::Unit { record } = self.inner.entry_mut(site)? {
            record.vitals.as_mut().expect("checked").life = 0.;
            let state = record.construction.as_mut().expect("checked");
            state.worker = None;
            state.assistants.clear();
            state.assistant_rate = 0.;
            state.assistant_next = [None; 2];
            state.assistant_period = [None; 2];
            state.canceled = true;
        }
        self.commit_training_debit(credit);
        self.commit_construction_events(
            events,
            Context {
                site,
                phase: Phase::Cancel,
            },
        );
        self.settle_construction_event(Some(Context {
            site,
            phase: Phase::Cancel,
        }));
        Ok(true)
    }

    pub(super) fn settle_construction_event(&mut self, context: Option<Context>) {
        let Some(context) = context else { return };
        if self.construction_event_pending(context) {
            return;
        }
        let result = (|| -> Result<(), Error> {
            let record = match self.executed_unit(context.site) {
                Ok(record) => record,
                Err(_) => return Ok(()),
            };
            let Some(state) = &record.construction else {
                return Ok(());
            };
            if context.phase == Phase::Cancel && state.canceled {
                self.remove_unit_canonical(context.site)?;
                return Ok(());
            }
            if context.phase != Phase::Start || !state.initial_pending || state.canceled {
                return Ok(());
            }
            let vitals = record
                .vitals
                .ok_or_else(|| self.construction_error("construction start vitals"))?;
            if vitals.life <= 0. || record.combat.as_ref().is_some_and(|c| c.dead) {
                return Ok(());
            }
            // Re-read callback-modified maxima; publication preflights the same numeric capability.
            let life = self.construction_math(
                BinOp::Mul,
                vitals.max_life,
                self.construction_rules()?.initial_life_fraction,
            )?;
            if let Entry::Unit { record } = self.inner.entry_mut(context.site)? {
                record.vitals.as_mut().expect("checked").life = life;
                let state = record.construction.as_mut().expect("checked");
                state.last_life = life;
                state.initial_pending = false;
            }
            Ok(())
        })();
        // Trigger actions can mutate the world before a later action fails. Retain that fault explicitly.
        if let Err(error) = result
            && let Ok(Entry::Unit { record }) = self.inner.entry_mut(context.site)
            && let Some(site) = &mut record.construction
        {
            site.fault = Some(error.to_string());
        }
    }

    fn prepare_construction_events(
        &mut self,
        site: Option<HandleId>,
        owner: HandleId,
        phase: Phase,
    ) -> Result<Vec<Event>, Error> {
        let suffix = match phase {
            Phase::Start => "START",
            Phase::Finish => "FINISH",
            Phase::Cancel => "CANCEL",
        };
        let player = self.source_constant_enumerand(
            &format!("EVENT_PLAYER_UNIT_CONSTRUCT_{suffix}"),
            "playerunitevent",
        )?;
        let unit = if phase == Phase::Start {
            None
        } else {
            Some(self.source_constant_enumerand(
                &format!("EVENT_UNIT_CONSTRUCT_{suffix}"),
                "unitevent",
            )?)
        };
        let source = self.unit_declaration()?.0;
        for name in [
            "GetConstructingStructure",
            "GetConstructedStructure",
            "GetCancelledStructure",
        ] {
            if let Some(native) = self.inner.program.natives().get(name) {
                Self::contract(&self.inner, name, &[], "unit", true, None)?;
                if native.source != source {
                    return Err(self.inner.error(name, Failure::Source));
                }
            }
        }
        let mut events = Vec::new();
        for entry in &self.inner.arena {
            let row = match entry {
                Entry::RegisteredUnitEvent {
                    trigger,
                    unit: target,
                    unitevent,
                    enumerand,
                } if Some(*target) == site && Some(*enumerand) == unit => {
                    Some((*trigger, None, *unitevent, None))
                }
                Entry::RegisteredPlayerUnitEvent(r)
                    if r.player == owner && r.enumerand == player =>
                {
                    Some((r.trigger, r.filter, r.playerunitevent, Some(owner)))
                }
                _ => None,
            };
            if let Some((trigger, filter, event, player)) = row {
                let filter = self.resolve_event_filter(filter)?;
                events
                    .try_reserve(1)
                    .map_err(|_| self.construction_error("construction event capacity"))?;
                events.push(Event {
                    trigger,
                    filter,
                    event,
                    player,
                });
            }
        }
        self.reserve_event_delivery(events.len())?;
        Ok(events)
    }
    fn commit_construction_events(&mut self, events: Vec<Event>, context: Context) {
        for event in events {
            self.push_reserved_event(
                event.trigger,
                event.filter,
                EventSubject {
                    unit: Some(context.site),
                    player: event.player,
                    construction: Some(context),
                    ..Default::default()
                },
                Some(event.event),
            );
        }
    }
}
