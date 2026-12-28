//! Per-player campaign script continuations over the admitted map world.
use crate::map_startup_host::NeutralStack;
use crate::native_game_clock::{Domain, Point, SleepRequest};
use crate::scripts::MapScripts;
use pcx_assets::AssetPath;
use pcx_script::{Host, OwnedVm, ScriptCall, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[path = "campaign_melee_difficulty.rs"]
pub mod melee_difficulty;

const MAX_PLAYERS: usize = 32;
const MAX_SLEEPERS: usize = 128;

#[derive(Clone)]
pub struct SourceNames {
    pub(crate) common: String,
    pub(crate) ai_common: String,
    pub(crate) fallback_prefix: String,
    pub(crate) pause: Result<crate::campaign_ai_pause_policy::Rules, String>,
    pub(crate) melee_difficulty: Option<melee_difficulty::Input>,
}

impl SourceNames {
    pub(crate) fn selected(image: &[u8]) -> Result<Self, String> {
        if crate::neutral_player::sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
            return Err("StartCampaignAI: selected client image differs".into());
        }
        let pe = crate::neutral_rule_input::Pe::parse(
            image,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 0,
                sections: 96,
            },
        )
        .map_err(|e| format!("StartCampaignAI image: {e}"))?;
        let push_target = |at: u32| -> Result<u32, String> {
            let bytes = pe.read_from(at, true).map_err(|e| e.to_string())?;
            let [0x68, a, b, c, d, ..] = bytes else {
                return Err(format!("StartCampaignAI image push at {at:#x}"));
            };
            Ok(u32::from_le_bytes([*a, *b, *c, *d]))
        };
        let call_target = |at: u32| -> Result<u32, String> {
            let bytes = pe.read_from(at, true).map_err(|e| e.to_string())?;
            let [0xe8, a, b, c, d, ..] = bytes else {
                return Err(format!("StartCampaignAI image call at {at:#x}"));
            };
            let relative = i32::from_le_bytes([*a, *b, *c, *d]);
            Ok(at.wrapping_add(5).wrapping_add_signed(relative))
        };
        if [0xac3505, 0xac351d, 0xac352c]
            .into_iter()
            .map(call_target)
            .collect::<Result<Vec<_>, _>>()?
            != [0xac02d0; 3]
            || call_target(0xac02f8)? != 0x4593b0
            || call_target(0xac035a)? != 0x4593b0
        {
            return Err("StartCampaignAI image loader call chain differs".into());
        }
        let mut names = Self::from_addresses(
            |va| {
                let bytes = pe.read_from(va, false).map_err(|e| e.to_string())?;
                let end = bytes
                    .iter()
                    .take(256)
                    .position(|&byte| byte == 0)
                    .ok_or("StartCampaignAI image string exceeds 255 bytes")?;
                std::str::from_utf8(&bytes[..end])
                    .map(str::to_owned)
                    .map_err(|e| e.to_string())
            },
            [
                push_target(0xac3500)?,
                push_target(0xac350f)?,
                push_target(0xac0326)?,
            ],
        )?;
        names.pause = crate::campaign_ai_pause_policy::Rules::read(image);
        Ok(names)
    }

    fn from_addresses(
        mut read: impl FnMut(u32) -> Result<String, String>,
        [common, ai_common, prefix]: [u32; 3],
    ) -> Result<Self, String> {
        let names = Self {
            common: read(common)?,
            ai_common: read(ai_common)?,
            fallback_prefix: read(prefix)?,
            pause: Err("PauseCompAI client rules are not admitted".into()),
            melee_difficulty: None,
        };
        for name in [&names.common, &names.ai_common] {
            AssetPath::new(name).map_err(|e| format!("StartCampaignAI image source: {e}"))?;
        }
        AssetPath::new(&format!("{}probe.ai", names.fallback_prefix))
            .map_err(|e| format!("StartCampaignAI image fallback: {e}"))?;
        Ok(names)
    }

    pub(crate) fn resolve(
        &self,
        reader: &pcx_assets::Resolver,
        name: &str,
    ) -> Result<pcx_assets::ResolvedAsset, String> {
        AssetPath::new(name).map_err(|e| e.to_string())?;
        match reader.resolve_bounded(name, 1 << 20) {
            Ok(asset) => Ok(asset),
            Err(pcx_assets::Error::MissingAsset { .. }) => reader
                .resolve_bounded(&format!("{}{name}", self.fallback_prefix), 1 << 20)
                .map_err(|e| format!("StartCampaignAI {name}: {e}")),
            Err(error) => Err(format!("StartCampaignAI {name}: {error}")),
        }
    }
}

type Loader = Box<dyn FnMut(&str) -> Result<Arc<MapScripts>, String> + Send + Sync>;

pub(crate) trait AiWorld: Host {
    fn ai_write_sleep_checkpoint(
        &self,
        _request: SleepRequest,
        _out: &mut pcx_script::checkpoint::Writer,
    ) -> Result<(), String> {
        Err("AI sleep checkpoint source is not admitted".into())
    }
    fn ai_read_sleep_checkpoint(
        &self,
        _input: &mut pcx_script::checkpoint::Reader<'_>,
    ) -> Result<SleepRequest, String> {
        Err("AI sleep checkpoint source is not admitted".into())
    }
    fn ai_native_queue_point(&self, _domain: Domain) -> Option<Point> {
        None
    }
    fn ai_prepare_native_sleep(
        &self,
        _domain: Domain,
        _delay: f32,
        _work: &mut usize,
    ) -> Result<Option<SleepRequest>, String> {
        Ok(None)
    }
    fn ai_activate_native_sleep(
        &self,
        _request: SleepRequest,
        _work: &mut usize,
    ) -> Result<SleepRequest, String> {
        Err("AI native clock is not admitted".into())
    }
    fn ai_advance_native_sleep(&self, _request: &mut SleepRequest) -> Result<bool, String> {
        Err("AI native clock is not admitted".into())
    }
    fn ai_rebase_native_sleep(&self, _request: &mut SleepRequest) -> Result<(), String> {
        Err("AI native clock is not admitted".into())
    }
    fn ai_begin_native_domain_callback(
        &mut self,
        _domain: Domain,
        _point: Point,
    ) -> Result<(), String> {
        Err("AI native clock is not admitted".into())
    }
    fn ai_end_native_domain_callback(&mut self) -> Result<(), String> {
        Err("AI native clock is not admitted".into())
    }

    fn ai_clock(&self) -> Option<f64>;
    fn ai_init_assault(&mut self, player: i32) -> Result<(), String>;
    fn ai_add_assault(&mut self, player: i32, quantity: i32, kind: i32) -> Result<bool, String>;
    fn ai_captain_is_full(&mut self, player: i32) -> Result<bool, String>;
    fn ai_captain_readiness(&mut self, player: i32) -> Result<i32, String>;
    fn ai_suicide_player(
        &mut self,
        player: i32,
        target: pcx_script::HandleId,
        check_full: bool,
    ) -> Result<bool, String>;
    fn ai_suicide_unit(&mut self, player: i32, count: i32, kind: i32) -> Result<(), String>;
    fn ai_teleport_captain(&mut self, player: i32, point: [f32; 2]) -> Result<(), String>;
    fn ai_clear_captain_targets(&mut self, player: i32) -> Result<(), String>;
    fn ai_captain_attack(&mut self, player: i32, point: [f32; 2]) -> Result<(), String>;
    fn ai_captain_vs(&mut self, player: i32, target: pcx_script::HandleId) -> Result<(), String>;
    fn ai_set_produce(
        &mut self,
        player: i32,
        quantity: i32,
        kind: i32,
        town: i32,
    ) -> Result<bool, String>;
    fn ai_synchronous_depth(&self) -> Result<usize, String> {
        Err("AI map callback owner is not admitted".into())
    }
    fn has_map_player_state_callbacks(&self) -> bool;
    fn ai_debug_text(&mut self) -> Result<(), String>;
    fn ai_fill_guard_posts(&mut self, player: i32) -> Result<(), String>;
    fn ai_return_guard_posts(&mut self, player: i32) -> Result<(), String>;
    fn ai_upgrade_level(&mut self, player: i32, upgrade: i32) -> Result<i32, String>;
    fn ai_upgrade_cost(&mut self, player: i32, upgrade: i32, lumber: bool) -> Result<i32, String>;
    fn ai_set_upgrade(&mut self, player: i32, upgrade: i32) -> Result<(), String>;
    fn ai_unit_amount(&mut self, player: i32, unit: i32, column: &str) -> Result<i32, String>;
    fn ai_unit_count(&mut self, player: i32, unit: i32, done: bool) -> Result<i32, String>;
    fn ai_ignored_units(&mut self, player: i32, unit: i32) -> Result<i32, String>;
    fn ai_player_unit_type_count(
        &mut self,
        player: Option<pcx_script::HandleId>,
        unit: i32,
    ) -> Result<i32, String>;
    /// Registers the player as active before its AI main runs. Returns whether
    /// this call created the context so a failed start can roll it back.
    fn ai_activate_player(&mut self, player: i32) -> Result<bool, String>;
    fn ai_deactivate_player(&mut self, player: i32) -> Result<(), String>;
    fn ai_set_target_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_units_flee(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_heroes_flee(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_groups_flee(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_new_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_campaign_mode(&mut self, player: i32) -> Result<(), String>;
    fn ai_set_replacement_count(&mut self, player: i32, count: i32) -> Result<(), String>;
    fn ai_set_slow_chopping(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_set_peons_repair(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_shift_town_spot(&mut self, player: i32, spot: [f32; 2]) -> Result<(), String>;
    fn ai_stop_gathering(&mut self, player: i32) -> Result<(), String>;
    fn ai_clear_harvest(&mut self, player: i32) -> Result<(), String>;
    fn ai_harvest_gold(&mut self, player: i32, town: i32, count: i32) -> Result<(), String>;
    fn ai_harvest_wood(&mut self, player: i32, town: i32, count: i32) -> Result<(), String>;
    fn ai_create_captains(&mut self, player: i32) -> Result<(), String>;
    fn ai_set_captain_home(
        &mut self,
        player: i32,
        selector: i32,
        home: [f32; 2],
    ) -> Result<(), String>;
    fn ai_set_group_timed_life(&mut self, player: i32, enabled: bool) -> Result<(), String>;
    fn ai_captain_group_size(&mut self, player: i32) -> Result<i32, String>;
    fn ai_captain_is_empty(&mut self, player: i32) -> Result<bool, String>;
    fn ai_captain_in_combat(&mut self, player: i32, attack: bool) -> Result<bool, String>;
    fn ai_add_defenders(&mut self, player: i32, quantity: i32, kind: i32) -> Result<bool, String>;
    fn ai_commands_waiting(&mut self, player: i32) -> Result<i32, String>;
    fn ai_last_command(&mut self, player: i32, native: &str) -> Result<(i32, i32), String>;
    fn ai_pop_command(&mut self, player: i32) -> Result<(), String>;
}

impl AiWorld for NeutralStack {
    fn ai_write_sleep_checkpoint(
        &self,
        request: SleepRequest,
        out: &mut pcx_script::checkpoint::Writer,
    ) -> Result<(), String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .write_sleep_checkpoint(request, Domain::Game, out)
    }
    fn ai_read_sleep_checkpoint(
        &self,
        input: &mut pcx_script::checkpoint::Reader<'_>,
    ) -> Result<SleepRequest, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .read_sleep_checkpoint(input, Domain::Game)
    }
    fn ai_init_assault(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .init_ai_assault(player)
            .map_err(|e| e.to_string())
    }
    fn ai_add_assault(&mut self, player: i32, quantity: i32, kind: i32) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .add_ai_assault(player, quantity, kind)
            .map_err(|e| e.to_string())
    }
    fn ai_captain_is_full(&mut self, player: i32) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .ai_captain_is_full(player)
            .map_err(|e| e.to_string())
    }
    fn ai_captain_readiness(&mut self, player: i32) -> Result<i32, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .ai_captain_readiness(player)
            .map_err(|e| e.to_string())
    }
    fn ai_suicide_player(
        &mut self,
        player: i32,
        target: pcx_script::HandleId,
        check_full: bool,
    ) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .suicide_ai_player(player, target, check_full)
            .map_err(|e| e.to_string())
    }
    fn ai_suicide_unit(&mut self, player: i32, count: i32, kind: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .suicide_unit(player, count, kind)
            .map_err(|e| e.to_string())
    }
    fn ai_teleport_captain(&mut self, player: i32, point: [f32; 2]) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .teleport_captain(player, point)
            .map_err(|e| e.to_string())
    }
    fn ai_clear_captain_targets(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .clear_captain_targets(player)
            .map_err(|e| e.to_string())
    }
    fn ai_captain_attack(&mut self, player: i32, point: [f32; 2]) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .captain_attack(player, point)
            .map_err(|e| e.to_string())
    }
    fn ai_captain_vs(&mut self, player: i32, target: pcx_script::HandleId) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .captain_vs(player, target)
            .map_err(|e| e.to_string())
    }
    fn ai_set_produce(
        &mut self,
        player: i32,
        quantity: i32,
        kind: i32,
        town: i32,
    ) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_produce(player, quantity, kind, town)
            .map_err(|error| error.to_string())
    }
    fn ai_return_guard_posts(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .return_ai_guard_posts(player)
            .map_err(|error| error.to_string())
    }
    fn ai_fill_guard_posts(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .fill_ai_guard_posts(player)
            .map_err(|error| error.to_string())
    }
    fn ai_add_defenders(&mut self, player: i32, quantity: i32, kind: i32) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .add_ai_defenders(player, quantity, kind)
            .map_err(|error| error.to_string())
    }
    fn ai_debug_text(&mut self) -> Result<(), String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .ai_debug_text()
            .map_err(|e| e.to_string())
    }
    fn ai_native_queue_point(&self, domain: Domain) -> Option<Point> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .native_queue_point(domain)
    }
    fn ai_prepare_native_sleep(
        &self,
        domain: Domain,
        delay: f32,
        work: &mut usize,
    ) -> Result<Option<SleepRequest>, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .prepare_native_sleep(domain, delay, work)
            .map_err(|e| e.to_string())
    }
    fn ai_activate_native_sleep(
        &self,
        request: SleepRequest,
        work: &mut usize,
    ) -> Result<SleepRequest, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .activate_native_sleep(request, work)
            .map_err(|e| e.to_string())
    }
    fn ai_advance_native_sleep(&self, request: &mut SleepRequest) -> Result<bool, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .advance_native_sleep(request)
            .map_err(|e| e.to_string())
    }
    fn ai_rebase_native_sleep(&self, request: &mut SleepRequest) -> Result<(), String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .rebase_native_sleep(request)
            .map_err(|e| e.to_string())
    }
    fn ai_begin_native_domain_callback(
        &mut self,
        domain: Domain,
        point: Point,
    ) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .begin_native_domain_callback(domain, point)
            .map_err(|e| e.to_string())
    }
    fn ai_end_native_domain_callback(&mut self) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .end_native_domain_callback()
            .map_err(|e| e.to_string())
    }
    fn ai_clock(&self) -> Option<f64> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .timer_game_time()
    }

    fn ai_synchronous_depth(&self) -> Result<usize, String> {
        Ok(self
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .synchronous_frame_depth())
    }
    fn has_map_player_state_callbacks(&self) -> bool {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .retained_player_state_events()
            .is_ok_and(|count| count > 0)
    }

    fn ai_upgrade_level(&mut self, player: i32, upgrade: i32) -> Result<i32, String> {
        let identity = self
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .player_identity(player)
            .ok_or("GetUpgradeLevel: AI player identity is not admitted")?;
        match self.native(
            "GetPlayerTechCount",
            &[
                Value::Handle(identity),
                Value::Int(upgrade),
                Value::Bool(true),
            ],
        )? {
            Value::Int(level) => Ok(level
                + i32::from(
                    self.inner()
                        .inner()
                        .inner()
                        .inner()
                        .inner()
                        .inner()
                        .has_pending_research(identity, upgrade),
                )),
            _ => Err("GetUpgradeLevel: player research returned a non-integer".into()),
        }
    }

    fn ai_upgrade_cost(&mut self, player: i32, upgrade: i32, lumber: bool) -> Result<i32, String> {
        let objects = self.inner().inner().inner().inner().inner().inner();
        let identity = objects
            .player_identity(player)
            .ok_or("upgrade cost: AI player identity is not admitted")?;
        objects
            .ai_upgrade_cost(identity, upgrade, lumber)
            .map_err(|e| e.to_string())
    }

    fn ai_set_upgrade(&mut self, player: i32, upgrade: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_upgrade(player, upgrade)
            .map_err(|e| e.to_string())
    }

    fn ai_unit_amount(&mut self, player: i32, unit: i32, column: &str) -> Result<i32, String> {
        let objects = self.inner().inner().inner().inner().inner().inner();
        let identity = objects
            .player_identity(player)
            .ok_or("campaign AI cost player identity is not admitted")?;
        objects
            .ai_unit_amount(identity, unit, column)
            .map_err(|e| e.to_string())
    }

    fn ai_activate_player(&mut self, player: i32) -> Result<bool, String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .activate_campaign_ai_player(player)
            .map_err(|e| e.to_string())
    }

    fn ai_unit_count(&mut self, player: i32, unit: i32, done: bool) -> Result<i32, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .ai_unit_count(player, unit, done)
            .map_err(|e| e.to_string())
    }

    fn ai_ignored_units(&mut self, player: i32, unit: i32) -> Result<i32, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .ai_ignored_units(player, unit)
            .map_err(|e| e.to_string())
    }

    fn ai_player_unit_type_count(
        &mut self,
        player: Option<pcx_script::HandleId>,
        unit: i32,
    ) -> Result<i32, String> {
        self.inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .inner()
            .ai_player_unit_type_count(player, unit)
            .map_err(|e| e.to_string())
    }

    fn ai_deactivate_player(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .deactivate_campaign_ai_player(player)
            .map_err(|e| e.to_string())
    }

    fn ai_set_target_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_target_heroes(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_units_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_units_flee(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_heroes_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_heroes_flee(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_groups_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_groups_flee(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_new_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_new_heroes(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_campaign_mode(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_campaign_mode(player)
            .map_err(|e| e.to_string())
    }

    fn ai_set_replacement_count(&mut self, player: i32, count: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_replacement_count(player, count)
            .map_err(|e| e.to_string())
    }

    fn ai_set_slow_chopping(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_slow_chopping(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_set_peons_repair(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_peons_repair(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_shift_town_spot(&mut self, player: i32, spot: [f32; 2]) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .shift_ai_town_spot(player, spot)
            .map_err(|e| e.to_string())
    }

    fn ai_stop_gathering(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .stop_ai_gathering(player)
            .map_err(|e| e.to_string())
    }
    fn ai_clear_harvest(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .clear_ai_harvest(player)
            .map_err(|e| e.to_string())
    }

    fn ai_commands_waiting(&mut self, player: i32) -> Result<i32, String> {
        let count = self
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .ai_commands_waiting(player);
        i32::try_from(count).map_err(|e| e.to_string())
    }

    fn ai_last_command(&mut self, player: i32, native: &str) -> Result<(i32, i32), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .ai_last_command(player, native)
            .map_err(|e| e.to_string())
    }

    fn ai_pop_command(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .pop_ai_command(player)
            .map_err(|e| e.to_string())
    }

    fn ai_harvest_gold(&mut self, player: i32, town: i32, count: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .harvest_ai_gold(player, town, count)
            .map_err(|error| error.to_string())
    }
    fn ai_harvest_wood(&mut self, player: i32, town: i32, count: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .harvest_ai_wood(player, town, count)
            .map_err(|error| error.to_string())
    }
    fn ai_create_captains(&mut self, player: i32) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .create_ai_captains(player)
            .map_err(|e| e.to_string())
    }

    fn ai_set_captain_home(
        &mut self,
        player: i32,
        selector: i32,
        home: [f32; 2],
    ) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_captain_home(player, selector, home)
            .map_err(|e| e.to_string())
    }

    fn ai_set_group_timed_life(&mut self, player: i32, enabled: bool) -> Result<(), String> {
        self.inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .inner_mut()
            .set_ai_group_timed_life(player, enabled)
            .map_err(|e| e.to_string())
    }

    fn ai_captain_group_size(&mut self, player: i32) -> Result<i32, String> {
        let objects = self.inner().inner().inner().inner().inner().inner();
        let owner = objects
            .player_identity(player)
            .ok_or("CaptainGroupSize: player is not admitted")?;
        objects
            .campaign_captain_group_size(owner)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "CaptainGroupSize: captain policy is not admitted".into())
    }

    fn ai_captain_is_empty(&mut self, player: i32) -> Result<bool, String> {
        let objects = self.inner().inner().inner().inner().inner().inner();
        let owner = objects
            .player_identity(player)
            .ok_or("CaptainIsEmpty: player is not admitted")?;
        objects
            .campaign_captain_is_empty(owner)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "CaptainIsEmpty: captain policy is not admitted".into())
    }
    fn ai_captain_in_combat(&mut self, player: i32, attack: bool) -> Result<bool, String> {
        let objects = self.inner().inner().inner().inner().inner().inner();
        let owner = objects
            .player_identity(player)
            .ok_or("CaptainInCombat: player is not admitted")?;
        objects
            .campaign_captain_in_combat(owner, attack)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "CaptainInCombat: captain policy or active player is absent".into())
    }
}

#[path = "campaign_ai_map_bridge.rs"]
mod map_bridge;

#[path = "campaign_ai_checkpoint.rs"]
mod checkpoint;
pub use checkpoint::CheckpointSource;
#[path = "campaign_ai_sleep.rs"]
mod native_sleep;
use native_sleep::AiSleep;
pub(crate) use native_sleep::{AiWake, AiWakeDelivery, PreparedAiSleepRows};

pub(crate) struct Runtime<W: AiWorld> {
    loader: Option<Loader>,
    active: BTreeMap<i32, OwnedVm<AiHost<W>>>,
    pending_retirement: BTreeSet<i32>,
    remaining_loads: usize,
    pause_rules: Result<crate::campaign_ai_pause_policy::Rules, String>,
    melee_difficulty: Option<melee_difficulty::Input>,
}

struct AiSource {
    requested: AssetPath,
    scripts: Arc<MapScripts>,
}

fn script_error<W: AiWorld>(vm: &mut OwnedVm<AiHost<W>>, error: &pcx_script::Error) -> String {
    let label = vm.error_source().map(str::to_owned);
    match &vm.host().source {
        Some(source) => format!(
            "{}: {}",
            source.requested,
            source.scripts.render_diagnostic(label.as_deref(), error)
        ),
        None => error.to_string(),
    }
}

impl<W: AiWorld> Default for Runtime<W> {
    fn default() -> Self {
        Self {
            loader: None,
            active: BTreeMap::new(),
            pending_retirement: BTreeSet::new(),
            remaining_loads: 64,
            pause_rules: Err("PauseCompAI client rules are not admitted".into()),
            melee_difficulty: None,
        }
    }
}

impl<W: AiWorld> Runtime<W> {
    pub(crate) fn set_melee_difficulty(&mut self, input: melee_difficulty::Input) {
        self.melee_difficulty = Some(input);
    }

    pub(crate) fn set_pause_rules(
        &mut self,
        rules: Result<crate::campaign_ai_pause_policy::Rules, String>,
    ) {
        self.pause_rules = rules;
    }

    pub(crate) fn pause(&mut self, player: i32, pause: bool) -> Result<(), String> {
        if self.pending_retirement.contains(&player) {
            return Err("PauseCompAI context is pending retirement".into());
        }
        let Some(vm) = self.active.get_mut(&player) else {
            return Ok(());
        };
        let rules = self.pause_rules.as_ref().map_err(Clone::clone)?;
        let previous = vm.host().pause_depth.unwrap_or(rules.initial);
        let next = if pause {
            previous.wrapping_add(1)
        } else {
            previous.wrapping_sub(1)
        };
        vm.host().pause_depth = Some(next);
        Ok(())
    }

    pub(crate) fn set_loader(
        &mut self,
        loader: impl FnMut(&str) -> Result<Arc<MapScripts>, String> + Send + Sync + 'static,
    ) {
        self.loader = Some(Box::new(loader));
    }

    pub(crate) fn start(
        &mut self,
        world: &mut Option<W>,
        player: i32,
        path: &str,
    ) -> Result<(), String> {
        self.start_with_bridge(world, player, path, false, &mut false)
    }

    pub(crate) fn start_with_bridge(
        &mut self,
        world: &mut Option<W>,
        player: i32,
        path: &str,
        bridge_enabled: bool,
        captured: &mut bool,
    ) -> Result<(), String> {
        *captured = false;
        if path.len() > 16 << 10 {
            return Err("StartCampaignAI: script path exceeds 16 KiB".into());
        }
        let path = AssetPath::new(path).map_err(|e| format!("StartCampaignAI: {e}"))?;
        if self.pending_retirement.contains(&player) {
            world
                .as_mut()
                .ok_or("StartCampaignAI: world is already lent")?
                .ai_deactivate_player(player)
                .map_err(|e| format!("StartCampaignAI player {player}: retirement: {e}"))?;
            self.pending_retirement.remove(&player);
            self.active.remove(&player);
            return Err(format!(
                "StartCampaignAI player {player}: failed context retired; retry start"
            ));
        }
        if self.active.contains_key(&player) {
            return Ok(());
        }
        if self.active.len() >= MAX_PLAYERS {
            return Err("StartCampaignAI: player budget".into());
        }
        let loader = self
            .loader
            .as_mut()
            .ok_or("StartCampaignAI: pinned AI source reader is missing")?;
        self.remaining_loads = self
            .remaining_loads
            .checked_sub(1)
            .ok_or("StartCampaignAI: source load attempt budget")?;
        let scripts = loader(path.as_str())?;
        admit_ai_natives(&scripts)?;
        let program = scripts.program();
        let entry = program
            .function("main")
            .ok_or("StartCampaignAI: AI main is missing")?;
        if entry.source != "the map script"
            || !entry.params.is_empty()
            || entry.ret.kind.name() != "nothing"
        {
            return Err("StartCampaignAI: AI main has wrong source or signature".into());
        }
        let mut inner = world
            .take()
            .ok_or("StartCampaignAI: world is already lent")?;
        let activated = match inner.ai_activate_player(player) {
            Ok(activated) => activated,
            Err(error) => {
                *world = Some(inner);
                return Err(format!("StartCampaignAI player {player}: {error}"));
            }
        };
        let mut host = AiHost::new(player, inner);
        host.source = Some(AiSource {
            requested: path,
            scripts: Arc::clone(&scripts),
        });
        host.melee_difficulty = self
            .melee_difficulty
            .as_ref()
            .ok_or_else(|| "MeleeDifficulty source input is not admitted".to_owned())
            .and_then(|input| input.for_player(player));
        let mut vm = OwnedVm::new_owned(scripts.shared_program(), host);
        let result = vm
            .init_globals()
            .and_then(|()| {
                let main = vm.program().function_id("main").expect("admitted AI main");
                vm.host().bridge_enabled = bridge_enabled;
                vm.run_thread_until_checkpoint(&[main]).map(|_| ())
            })
            .map_err(|error| script_error(&mut vm, &error));
        *captured = vm.host().pending_map.is_some();
        let mut borrowed = vm.host().world.take().expect("AI world is lent");
        let retirement = if result.is_err() && activated {
            borrowed.ai_deactivate_player(player)
        } else {
            Ok(())
        };
        *world = Some(borrowed);
        if let Err(error) = retirement {
            self.active.insert(player, vm);
            self.pending_retirement.insert(player);
            return Err(format!(
                "StartCampaignAI player {player}: {}; retirement: {error}",
                result.as_ref().expect_err("failed AI execution")
            ));
        }
        result.map_err(|e| format!("StartCampaignAI player {player}: {e}"))?;
        self.active.insert(player, vm);
        Ok(())
    }

    pub(crate) fn next_wake(&mut self, until: f64) -> Option<(f64, i32, u64)> {
        self.active
            .iter_mut()
            .filter(|(player, _)| !self.pending_retirement.contains(player))
            .filter_map(|(&player, vm)| {
                vm.host()
                    .sleepers
                    .iter()
                    .filter_map(move |(&ticket, sleep)| {
                        sleep
                            .legacy_deadline
                            .filter(|&deadline| deadline <= until)
                            .map(|deadline| (deadline, player, ticket))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)))
    }

    #[cfg(test)]
    pub(crate) fn resume(
        &mut self,
        world: &mut Option<W>,
        player: i32,
        ticket: u64,
    ) -> Result<(), String> {
        self.resume_with_capture(world, player, ticket, &mut false)
    }

    pub(crate) fn resume_with_capture(
        &mut self,
        world: &mut Option<W>,
        player: i32,
        ticket: u64,
        captured: &mut bool,
    ) -> Result<(), String> {
        *captured = false;
        if self.pending_retirement.contains(&player) {
            return Err("campaign AI context is pending retirement".into());
        }
        if self
            .active
            .get_mut(&player)
            .and_then(|vm| vm.host().sleepers.get(&ticket))
            .and_then(|sleep| sleep.native)
            .and_then(SleepRequest::boundary)
            .is_some()
        {
            return Err("native AI sleep requires native Game delivery".into());
        }
        if let Some(vm) = self.active.get_mut(&player)
            && vm.host().pause_depth.is_some_and(|depth| depth != 0)
        {
            let period = self
                .pause_rules
                .as_ref()
                .map_err(Clone::clone)?
                .retry_seconds;
            let now = world
                .as_ref()
                .and_then(AiWorld::ai_clock)
                .ok_or("PauseCompAI canonical clock is missing")?;
            let next = now + period;
            if !next.is_finite() || next <= now {
                return Err("PauseCompAI retry deadline is invalid".into());
            }
            let deadline = vm
                .host()
                .sleepers
                .get_mut(&ticket)
                .ok_or("PauseCompAI wake ticket is missing")?;
            let legacy = deadline
                .legacy_deadline
                .ok_or("PauseCompAI legacy deadline is absent")?;
            if now < legacy {
                return Err("PauseCompAI clock has not reached wake deadline".into());
            }
            deadline.legacy_deadline = Some(next);
            return Ok(());
        }
        if !self.active.contains_key(&player) {
            return Err("campaign AI player is not running".into());
        }
        let borrowed = world.take().ok_or("campaign AI world is already lent")?;
        let mut vm = self.active.remove(&player).expect("checked AI player");
        vm.host().world = Some(borrowed);
        let result = vm
            .resume_thread_until_checkpoint(ticket)
            .map(|_| ())
            .map_err(|error| script_error(&mut vm, &error));
        *captured = vm.host().pending_map.is_some();
        *world = vm.host().world.take();
        if result.is_ok() {
            self.active.insert(player, vm);
        } else if let Some(world) = world.as_mut()
            && let Err(error) = world.ai_deactivate_player(player)
        {
            self.active.insert(player, vm);
            self.pending_retirement.insert(player);
            return Err(format!(
                "campaign AI player {player}: {}; retirement: {error}",
                result.as_ref().expect_err("failed AI execution")
            ));
        }
        result.map_err(|e| format!("campaign AI player {player}: {e}"))
    }

    #[cfg(test)]
    pub(crate) fn global(&self, player: i32, name: &str) -> Option<Value> {
        self.active.get(&player).map(|vm| vm.global(name))
    }
}

fn admit_ai_natives(scripts: &MapScripts) -> Result<(), String> {
    let source = &scripts
        .digests
        .get(1)
        .ok_or("StartCampaignAI: AI common source is missing")?
        .label;
    for (name, params, result) in [
        ("GetAiPlayer", &[][..], "integer"),
        ("Sleep", &["real"][..], "nothing"),
        ("StartThread", &["code"][..], "nothing"),
        ("GetUpgradeLevel", &["integer"][..], "integer"),
        ("GetUnitGoldCost", &["integer"][..], "integer"),
        ("GetUnitWoodCost", &["integer"][..], "integer"),
    ] {
        let native = scripts
            .program()
            .natives()
            .get(name)
            .ok_or_else(|| format!("StartCampaignAI: {name} has no unambiguous declaration"))?;
        if native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != params.len()
            || native
                .params
                .iter()
                .zip(params)
                .any(|(param, expected)| param.ty.array || param.ty.kind.name() != *expected)
            || native.ret.array
            || native.ret.kind.name() != result
        {
            return Err(format!(
                "StartCampaignAI: {name} AI common declaration differs"
            ));
        }
    }
    let common = &scripts
        .digests
        .first()
        .ok_or("StartCampaignAI: common source is missing")?
        .label;
    for name in ["GetFoodMade", "GetFoodUsed"] {
        let Some(native) = scripts.program().natives().get(name) else {
            if scripts.program().natives().ambiguous(name).is_some() {
                return Err(format!(
                    "StartCampaignAI: {name} common declaration is ambiguous"
                ));
            }
            continue;
        };
        if native.source != *common
            || !native.also_declared_in.is_empty()
            || !native.is_constant
            || native.params.len() != 1
            || native.params[0].ty.array
            || native.params[0].ty.kind.name() != "integer"
            || native.ret.array
            || native.ret.kind.name() != "integer"
        {
            return Err(format!(
                "StartCampaignAI: {name} common declaration differs"
            ));
        }
    }
    for name in [
        "SetTargetHeroes",
        "SetUnitsFlee",
        "SetHeroesFlee",
        "SetGroupsFlee",
        "SetNewHeroes",
        "SetSlowChopping",
        "SetPeonsRepair",
        "GroupTimedLife",
    ] {
        let Some(native) = scripts.program().natives().get(name) else {
            continue;
        };
        let expected = scripts
            .digests
            .get(1)
            .ok_or("StartCampaignAI: AI common source is missing")?
            .label
            .as_str();
        if native.source != expected
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != 1
            || native.params[0].ty.array
            || native.params[0].ty.kind.name() != "boolean"
            || native.ret.array
            || native.ret.kind.name() != "nothing"
        {
            return Err(format!(
                "StartCampaignAI: {name} AI common declaration differs"
            ));
        }
    }
    for (name, params) in [
        ("GetUnitCount", &["integer"][..]),
        ("GetUnitCountDone", &["integer"][..]),
        ("GetUnitBuildTime", &["integer"][..]),
        ("IgnoredUnits", &["integer"][..]),
        ("GetPlayerUnitTypeCount", &["player", "integer"][..]),
        ("GetUpgradeGoldCost", &["integer"][..]),
        ("GetUpgradeWoodCost", &["integer"][..]),
    ] {
        let Some(native) = scripts.program().natives().get(name) else {
            continue;
        };
        if native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != params.len()
            || native
                .params
                .iter()
                .zip(params)
                .any(|(p, expected)| p.ty.array || p.ty.kind.name() != *expected)
            || native.ret.array
            || native.ret.kind.name() != "integer"
        {
            return Err(format!(
                "StartCampaignAI: {name} AI common declaration differs"
            ));
        }
    }
    if let Some(native) = scripts.program().natives().get("SetUpgrade")
        && (native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != 1
            || native.params[0].ty.array
            || native.params[0].ty.kind.name() != "integer"
            || native.ret.array
            || native.ret.kind.name() != "boolean")
    {
        return Err("StartCampaignAI: SetUpgrade AI common declaration differs".into());
    }
    if let Some(native) = scripts.program().natives().get("StopGathering")
        && (native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || !native.params.is_empty()
            || native.ret.array
            || native.ret.kind.name() != "nothing")
    {
        return Err("StartCampaignAI: StopGathering AI common declaration differs".into());
    }
    if scripts
        .program()
        .natives()
        .ambiguous("ClearHarvestAI")
        .is_some()
    {
        return Err("StartCampaignAI: ClearHarvestAI AI common declaration is ambiguous".into());
    }
    for (name, params) in [
        ("CreateCaptains", &[][..]),
        ("FillGuardPosts", &[][..]),
        ("ReturnGuardPosts", &[][..]),
        ("ClearHarvestAI", &[][..]),
        ("HarvestGold", &["integer", "integer"][..]),
        ("HarvestWood", &["integer", "integer"][..]),
        ("SetCampaignAI", &[][..]),
        ("SetReplacementCount", &["integer"][..]),
        ("SetCaptainHome", &["integer", "real", "real"][..]),
        ("ShiftTownSpot", &["real", "real"][..]),
        ("DisplayText", &["integer", "string"][..]),
        ("DisplayTextI", &["integer", "string", "integer"][..]),
        (
            "DisplayTextII",
            &["integer", "string", "integer", "integer"][..],
        ),
        (
            "DisplayTextIII",
            &["integer", "string", "integer", "integer", "integer"][..],
        ),
    ] {
        let Some(native) = scripts.program().natives().get(name) else {
            if scripts.program().natives().ambiguous(name).is_some() {
                return Err(format!(
                    "StartCampaignAI: {name} AI common declaration is ambiguous"
                ));
            }
            continue;
        };
        if native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != params.len()
            || native
                .params
                .iter()
                .zip(params)
                .any(|(param, expected)| param.ty.array || param.ty.kind.name() != *expected)
            || native.ret.array
            || native.ret.kind.name() != "nothing"
        {
            return Err(format!(
                "StartCampaignAI: {name} AI common declaration differs"
            ));
        }
    }
    for (name, params, result) in [
        ("MeleeDifficulty", &[][..], "integer"),
        ("CaptainGroupSize", &[][..], "integer"),
        ("CaptainIsEmpty", &[][..], "boolean"),
        ("CaptainInCombat", &["boolean"][..], "boolean"),
        ("AddDefenders", &["integer", "integer"][..], "boolean"),
        ("CommandsWaiting", &[][..], "integer"),
        ("GetLastCommand", &[][..], "integer"),
        ("GetLastData", &[][..], "integer"),
        ("PopLastCommand", &[][..], "nothing"),
    ] {
        let Some(native) = scripts.program().natives().get(name) else {
            if scripts.program().natives().ambiguous(name).is_some() {
                return Err(format!(
                    "StartCampaignAI: {name} AI common declaration is ambiguous"
                ));
            }
            continue;
        };
        if native.source != *source
            || !native.also_declared_in.is_empty()
            || native.is_constant
            || native.params.len() != params.len()
            || native
                .params
                .iter()
                .zip(params)
                .any(|(param, kind)| param.ty.array || param.ty.kind.name() != *kind)
            || native.ret.array
            || native.ret.kind.name() != result
        {
            return Err(format!(
                "StartCampaignAI: {name} AI common declaration differs"
            ));
        }
    }
    Ok(())
}

#[derive(Debug)]
pub(crate) struct AiMapCall {
    pub base_depth: usize,
    pub call: ScriptCall,
}

pub(crate) struct AiHost<W: AiWorld> {
    player: i32,
    source: Option<AiSource>,
    melee_difficulty: Result<i32, String>,
    world: Option<W>,
    pending_sleep: Option<Result<AiSleep, String>>,
    pause_depth: Option<i32>,
    sleepers: BTreeMap<u64, AiSleep>,
    next_ticket: u64,
    bridge_enabled: bool,
    pending_map: Option<AiMapCall>,
}

impl<W: AiWorld> AiHost<W> {
    fn new(player: i32, world: W) -> Self {
        Self {
            player,
            source: None,
            melee_difficulty: Err("MeleeDifficulty source input is not admitted".into()),
            world: Some(world),
            pending_sleep: None,
            pause_depth: None,
            sleepers: BTreeMap::new(),
            next_ticket: 0,
            bridge_enabled: false,
            pending_map: None,
        }
    }

    fn world(&self) -> Result<&W, String> {
        self.world
            .as_ref()
            .ok_or("campaign AI world is not lent".into())
    }

    fn world_mut(&mut self) -> Result<&mut W, String> {
        self.world
            .as_mut()
            .ok_or("campaign AI world is not lent".into())
    }
}

impl<W: AiWorld> Host for AiHost<W> {
    fn script_entry_error(&self) -> Option<String> {
        self.world.as_ref().and_then(Host::script_entry_error)
    }
    fn retain_script_failure(&mut self, diagnostic: &str) {
        if let Some(world) = self.world.as_mut() {
            world.retain_script_failure(diagnostic);
        }
    }

    fn checkpoint(&mut self, name: &str, args: &[Value]) -> Result<bool, String> {
        if name != "SetPlayerState" || !self.world()?.has_map_player_state_callbacks() {
            return Ok(false);
        }
        if !self.bridge_enabled {
            return Err("SetPlayerState: map callbacks from campaign AI initializer or direct host are not admitted".into());
        }
        if self.pending_map.is_some() {
            return Err("campaign AI map callback is already pending".into());
        }
        let base_depth = self.world()?.ai_synchronous_depth()?;
        self.pending_map = Some(AiMapCall {
            base_depth,
            call: ScriptCall::Return(Value::Null),
        });
        let call = self
            .world_mut()?
            .begin_script_call(name, args)?
            .ok_or("campaign AI callback capture was not admitted")?;
        self.pending_map
            .as_mut()
            .expect("reserved map callback")
            .call = call;
        Ok(true)
    }

    fn string_case(&self, bytes: &[u8], upper: bool) -> Result<pcx_script::ScriptString, String> {
        self.world()?.string_case(bytes, upper)
    }
    fn substring(
        &self,
        bytes: &[u8],
        start: i32,
        end: i32,
    ) -> Result<Option<pcx_script::ScriptString>, String> {
        self.world()?.substring(bytes, start, end)
    }
    fn string_hash(&self, bytes: &[u8]) -> Result<i32, String> {
        self.world()?.string_hash(bytes)
    }
    fn native_table_string(&self, id: u32) -> Result<Option<String>, String> {
        self.world()?.native_table_string(id)
    }
    fn real_ops(&self) -> Option<&dyn pcx_script::RealOps> {
        self.world.as_ref().and_then(Host::real_ops)
    }

    fn begin_script_call(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Option<ScriptCall>, String> {
        if name == "StartThread" {
            let [Value::Code(id)] = args else {
                return Err("StartThread: expected AI callback".into());
            };
            return Ok(Some(ScriptCall::Spawn(vec![*id])));
        }
        Ok(None)
    }

    fn suspend(&mut self, name: &str, args: &[Value]) -> bool {
        name == "Sleep" && self.suspend_sleep(args)
    }
    fn park_thread(&mut self) -> Result<u64, String> {
        self.park_sleep()
    }
    fn resume_thread(&mut self, ticket: u64) -> Result<(), String> {
        self.resume_sleep(ticket)
    }

    fn leave_thread(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        match name {
            "MeleeDifficulty" => {
                if !args.is_empty() {
                    return Err("MeleeDifficulty: expected no arguments".into());
                }
                self.melee_difficulty
                    .as_ref()
                    .map(|&value| Value::Int(value))
                    .map_err(Clone::clone)
            }
            "ReturnGuardPosts" => {
                if !args.is_empty() {
                    return Err("ReturnGuardPosts: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_return_guard_posts(player)?;
                Ok(Value::Null)
            }
            "FillGuardPosts" => {
                if !args.is_empty() {
                    return Err("FillGuardPosts: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_fill_guard_posts(player)?;
                Ok(Value::Null)
            }
            "GetAiPlayer" if args.is_empty() => Ok(Value::Int(self.player)),
            "GetFoodMade" | "GetFoodUsed" => {
                if !matches!(args, [Value::Int(_)]) {
                    return Err(format!("{name}: expected one integer unit ID"));
                }
                self.world_mut()?.native(name, args)
            }
            "Player"
            | "GetPlayers"
            | "GetPlayerState"
            | "GetGameDifficulty"
            | "GetPlayerNeutralPassive"
            | "GetPlayerNeutralAggressive" => self.world_mut()?.native(name, args),
            name if name.starts_with("Convert") && matches!(args, [Value::Int(_)]) => {
                self.world_mut()?.native(name, args)
            }
            "SetPlayerState" => {
                if self.world()?.has_map_player_state_callbacks() {
                    return Err(
                        "SetPlayerState: map callbacks from campaign AI are not admitted".into(),
                    );
                }
                self.world_mut()?.native(name, args)
            }
            "GetUpgradeLevel" => {
                let [Value::Int(upgrade)] = args else {
                    return Err("GetUpgradeLevel: expected an integer upgrade ID".into());
                };
                let player = self.player;
                Ok(Value::Int(
                    self.world_mut()?.ai_upgrade_level(player, *upgrade)?,
                ))
            }
            "DisplayText" | "DisplayTextI" | "DisplayTextII" | "DisplayTextIII" => {
                let expected = match name {
                    "DisplayText" => 2,
                    "DisplayTextI" => 3,
                    "DisplayTextII" => 4,
                    _ => 5,
                };
                if args.len() != expected
                    || !matches!(args[0], Value::Int(_))
                    || !matches!(args[1], Value::Str(_) | Value::Null)
                    || args[2..]
                        .iter()
                        .any(|value| !matches!(value, Value::Int(_)))
                {
                    return Err(format!(
                        "{name}: expected integer player, string, and {} integer values",
                        expected - 2
                    ));
                }
                self.world_mut()?
                    .ai_debug_text()
                    .map_err(|e| format!("{name}: {e}"))?;
                Ok(Value::Null)
            }
            "GetUpgradeGoldCost" | "GetUpgradeWoodCost" => {
                let [Value::Int(upgrade)] = args else {
                    return Err(format!("{name}: expected an integer upgrade ID"));
                };
                let player = self.player;
                Ok(Value::Int(self.world_mut()?.ai_upgrade_cost(
                    player,
                    *upgrade,
                    name == "GetUpgradeWoodCost",
                )?))
            }
            // The native returns false whether or not an order was issued (exe 0xab7680 zeroes
            // the result after calling the AI player's method).
            "SetUpgrade" => {
                let [Value::Int(upgrade)] = args else {
                    return Err("SetUpgrade: expected an integer upgrade ID".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_upgrade(player, *upgrade)?;
                Ok(Value::Bool(false))
            }
            "GetUnitGoldCost" | "GetUnitWoodCost" | "GetUnitBuildTime" => {
                let [Value::Int(unit)] = args else {
                    return Err(format!("{name}: expected an integer unit ID"));
                };
                let column = match name {
                    "GetUnitGoldCost" => "goldcost",
                    "GetUnitWoodCost" => "lumbercost",
                    _ => "bldtm",
                };
                let player = self.player;
                Ok(Value::Int(
                    self.world_mut()?.ai_unit_amount(player, *unit, column)?,
                ))
            }
            "GetUnitCount" | "GetUnitCountDone" => {
                let [Value::Int(unit)] = args else {
                    return Err(format!("{name}: expected one integer unit ID"));
                };
                let player = self.player;
                Ok(Value::Int(self.world_mut()?.ai_unit_count(
                    player,
                    *unit,
                    name == "GetUnitCountDone",
                )?))
            }
            "IgnoredUnits" => {
                let [Value::Int(unit)] = args else {
                    return Err("IgnoredUnits: expected one integer unit ID".into());
                };
                let player = self.player;
                Ok(Value::Int(
                    self.world_mut()?.ai_ignored_units(player, *unit)?,
                ))
            }
            "GetPlayerUnitTypeCount" => {
                let [owner, Value::Int(unit)] = args else {
                    return Err("GetPlayerUnitTypeCount: expected player, integer".into());
                };
                let owner = match owner {
                    Value::Null => None,
                    Value::Handle(owner) => Some(*owner),
                    _ => return Err("GetPlayerUnitTypeCount: expected player, integer".into()),
                };
                Ok(Value::Int(
                    self.world_mut()?.ai_player_unit_type_count(owner, *unit)?,
                ))
            }
            "SetTargetHeroes" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetTargetHeroes: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_target_heroes(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetUnitsFlee" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetUnitsFlee: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_units_flee(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetHeroesFlee" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetHeroesFlee: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_heroes_flee(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetGroupsFlee" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetGroupsFlee: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_groups_flee(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetNewHeroes" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetNewHeroes: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_new_heroes(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetSlowChopping" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetSlowChopping: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_slow_chopping(player, *enabled)?;
                Ok(Value::Null)
            }
            "SetPeonsRepair" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("SetPeonsRepair: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_peons_repair(player, *enabled)?;
                Ok(Value::Null)
            }
            "ShiftTownSpot" => {
                let [Value::Real(x), Value::Real(y)] = args else {
                    return Err("ShiftTownSpot: expected real, real".into());
                };
                let player = self.player;
                self.world_mut()?.ai_shift_town_spot(player, [*x, *y])?;
                Ok(Value::Null)
            }
            "StopGathering" => {
                if !args.is_empty() {
                    return Err("StopGathering: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_stop_gathering(player)?;
                Ok(Value::Null)
            }
            "ClearHarvestAI" => {
                if !args.is_empty() {
                    return Err("ClearHarvestAI: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_clear_harvest(player)?;
                Ok(Value::Null)
            }
            "HarvestGold" => {
                let [Value::Int(town), Value::Int(count)] = args else {
                    return Err("HarvestGold: expected town and worker count integers".into());
                };
                let player = self.player;
                self.world_mut()?.ai_harvest_gold(player, *town, *count)?;
                Ok(Value::Null)
            }
            "HarvestWood" => {
                let [Value::Int(town), Value::Int(count)] = args else {
                    return Err("HarvestWood: expected town and worker count integers".into());
                };
                let player = self.player;
                self.world_mut()?.ai_harvest_wood(player, *town, *count)?;
                Ok(Value::Null)
            }
            "CreateCaptains" => {
                if !args.is_empty() {
                    return Err("CreateCaptains: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_create_captains(player)?;
                Ok(Value::Null)
            }
            "SetCaptainHome" => {
                let [Value::Int(selector), Value::Real(x), Value::Real(y)] = args else {
                    return Err("SetCaptainHome: expected integer, real, real".into());
                };
                let player = self.player;
                self.world_mut()?
                    .ai_set_captain_home(player, *selector, [*x, *y])?;
                Ok(Value::Null)
            }
            "SetCampaignAI" => {
                if !args.is_empty() {
                    return Err("SetCampaignAI: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_set_campaign_mode(player)?;
                Ok(Value::Null)
            }
            "SetReplacementCount" => {
                let [Value::Int(count)] = args else {
                    return Err("SetReplacementCount: expected one integer".into());
                };
                let player = self.player;
                self.world_mut()?.ai_set_replacement_count(player, *count)?;
                Ok(Value::Null)
            }
            "GroupTimedLife" => {
                let [Value::Bool(enabled)] = args else {
                    return Err("GroupTimedLife: expected a boolean".into());
                };
                let player = self.player;
                self.world_mut()?
                    .ai_set_group_timed_life(player, *enabled)?;
                Ok(Value::Null)
            }
            "AddDefenders" => {
                let [Value::Int(quantity), Value::Int(kind)] = args else {
                    return Err("AddDefenders: expected quantity and unit type integers".into());
                };
                let player = self.player;
                Ok(Value::Bool(
                    self.world_mut()?
                        .ai_add_defenders(player, *quantity, *kind)?,
                ))
            }
            "CommandsWaiting" | "GetLastCommand" | "GetLastData" | "PopLastCommand" => {
                if !args.is_empty() {
                    return Err(format!("{name}: expected no arguments"));
                }
                let player = self.player;
                match name {
                    "CommandsWaiting" => {
                        Ok(Value::Int(self.world_mut()?.ai_commands_waiting(player)?))
                    }
                    "GetLastCommand" => Ok(Value::Int(
                        self.world_mut()?.ai_last_command(player, name)?.0,
                    )),
                    "GetLastData" => Ok(Value::Int(
                        self.world_mut()?.ai_last_command(player, name)?.1,
                    )),
                    _ => {
                        self.world_mut()?.ai_pop_command(player)?;
                        Ok(Value::Null)
                    }
                }
            }
            "CaptainGroupSize" => {
                if !args.is_empty() {
                    return Err("CaptainGroupSize: expected no arguments".into());
                }
                let player = self.player;
                Ok(Value::Int(self.world_mut()?.ai_captain_group_size(player)?))
            }
            "CaptainInCombat" => {
                let [Value::Bool(attack)] = args else {
                    return Err("CaptainInCombat: expected one boolean".into());
                };
                let player = self.player;
                Ok(Value::Bool(
                    self.world_mut()?.ai_captain_in_combat(player, *attack)?,
                ))
            }
            "CaptainIsEmpty" => {
                if !args.is_empty() {
                    return Err("CaptainIsEmpty: expected no arguments".into());
                }
                let player = self.player;
                Ok(Value::Bool(self.world_mut()?.ai_captain_is_empty(player)?))
            }
            "InitAssault" => {
                if !args.is_empty() {
                    return Err("InitAssault: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_init_assault(player)?;
                Ok(Value::Null)
            }
            "AddAssault" => {
                let [Value::Int(quantity), Value::Int(kind)] = args else {
                    return Err("AddAssault: expected quantity and unit type".into());
                };
                let player = self.player;
                self.world_mut()?
                    .ai_add_assault(player, *quantity, *kind)
                    .map(Value::Bool)
            }
            "CaptainIsFull" | "CaptainReadiness" => {
                if !args.is_empty() {
                    return Err(format!("{name}: expected no arguments"));
                }
                let player = self.player;
                if name == "CaptainIsFull" {
                    self.world_mut()?
                        .ai_captain_is_full(player)
                        .map(Value::Bool)
                } else {
                    self.world_mut()?
                        .ai_captain_readiness(player)
                        .map(Value::Int)
                }
            }
            "SuicidePlayer" => {
                let [Value::Handle(target), Value::Bool(check_full)] = args else {
                    return Err("SuicidePlayer: expected player and check-full boolean".into());
                };
                let player = self.player;
                self.world_mut()?
                    .ai_suicide_player(player, *target, *check_full)
                    .map(Value::Bool)
            }
            "SuicideUnit" => {
                let [Value::Int(count), Value::Int(kind)] = args else {
                    return Err("SuicideUnit: expected count and unit type".into());
                };
                let player = self.player;
                self.world_mut()?.ai_suicide_unit(player, *count, *kind)?;
                Ok(Value::Null)
            }
            "TeleportCaptain" => {
                let [Value::Real(x), Value::Real(y)] = args else {
                    return Err("TeleportCaptain: expected two reals".into());
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err("TeleportCaptain: finite coordinates required".into());
                }
                let player = self.player;
                self.world_mut()?.ai_teleport_captain(player, [*x, *y])?;
                Ok(Value::Null)
            }
            "ClearCaptainTargets" => {
                if !args.is_empty() {
                    return Err("ClearCaptainTargets: expected no arguments".into());
                }
                let player = self.player;
                self.world_mut()?.ai_clear_captain_targets(player)?;
                Ok(Value::Null)
            }
            "CaptainAttack" => {
                let [Value::Real(x), Value::Real(y)] = args else {
                    return Err("CaptainAttack: expected two reals".into());
                };
                if !x.is_finite() || !y.is_finite() {
                    return Err("CaptainAttack: finite coordinates required".into());
                }
                let player = self.player;
                self.world_mut()?.ai_captain_attack(player, [*x, *y])?;
                Ok(Value::Null)
            }
            "CaptainVsUnits" | "CaptainVsPlayer" => {
                let [Value::Handle(target)] = args else {
                    return Err(format!("{name}: expected one player"));
                };
                let player = self.player;
                self.world_mut()?.ai_captain_vs(player, *target)?;
                Ok(Value::Null)
            }
            "SetProduce" => {
                let [Value::Int(quantity), Value::Int(kind), Value::Int(town)] = args else {
                    return Err("SetProduce: expected quantity, unit type and town integers".into());
                };
                let player = self.player;
                self.world_mut()?
                    .ai_set_produce(player, *quantity, *kind, *town)
                    .map(Value::Bool)
            }
            "Sleep" => Err(self.sleep_refusal()),
            _ => Err(format!(
                "campaign AI native {name} has no source-qualified world behavior"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scripts::{AssetIdentity, ScriptAsset};
    use pcx_assets::{
        ArchiveLayer, ContentSource, GameMode, LayerKind, SourceContent, SourceError, SourceInfo,
    };
    use pcx_script::HandleId;
    use std::num::NonZeroU64;
    use std::sync::Mutex;

    mod melee_difficulty_tests {
        include!("campaign_melee_difficulty_host_tests.rs");
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    struct State {
        clock: f64,
        gold: BTreeMap<u64, i32>,
        unit_counts: BTreeMap<(i32, i32, bool), i32>,
        ignored_counts: BTreeMap<(i32, i32), i32>,
        player_unit_counts: BTreeMap<(HandleId, i32), i32>,
        callbacks: bool,
        map_owner: bool,
        capture_error: bool,
        silent_debug: bool,
        active: BTreeMap<i32, bool>,
        target_heroes: BTreeMap<i32, bool>,
        units_flee: BTreeMap<i32, bool>,
        heroes_flee: BTreeMap<i32, bool>,
        groups_flee: BTreeMap<i32, bool>,
        new_heroes: BTreeMap<i32, bool>,
        campaign_modes: BTreeSet<i32>,
        replacement_counts: BTreeMap<i32, i32>,
        guard_fills: Vec<i32>,
        guard_returns: Vec<i32>,
        slow_chopping: BTreeMap<i32, bool>,
        peons_repair: BTreeMap<i32, bool>,
        town_spots: BTreeMap<i32, [f32; 2]>,
        gathering: BTreeMap<i32, bool>,
        harvest_clears: BTreeMap<i32, usize>,
        gold_requests: Vec<(i32, i32, i32)>,
        wood_requests: Vec<(i32, i32, i32)>,
        captain_creates: BTreeMap<i32, usize>,
        captain_homes: Vec<(i32, i32, [f32; 2])>,
        captain_combat: BTreeMap<(i32, bool), bool>,
        defender_requests: Vec<(i32, i32, i32)>,
        group_timed_life: BTreeMap<i32, bool>,
        retirement_blocked: bool,
        production_requests: Vec<(i32, i32, i32, i32)>,
        upgrade_costs: Vec<(i32, i32, bool)>,
        upgrade_orders: Vec<(i32, i32)>,
        assault_calls: Vec<(i32, &'static str)>,
        suicide_units: Vec<(i32, i32, i32)>,
        teleport_captains: Vec<(i32, f32, f32)>,
        cleared_captain_targets: Vec<i32>,
        captain_attacks: Vec<(i32, f32, f32)>,
        captain_vs: Vec<(i32, HandleId)>,
    }

    #[test]
    fn production_dispatch_preserves_owner_arguments_and_acceptance() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(7, World(Arc::clone(&shared)));
        let kind = i32::from_be_bytes(*b"u123");
        for quantity in [2, 3] {
            assert_eq!(
                host.native(
                    "SetProduce",
                    &[Value::Int(quantity), Value::Int(kind), Value::Int(-1)]
                )
                .unwrap(),
                Value::Bool(quantity == 2)
            );
        }
        assert_eq!(
            shared.lock().unwrap().production_requests,
            vec![(7, 2, kind, -1), (7, 3, kind, -1)]
        );
        assert!(
            host.native("SetProduce", &[Value::Int(3)])
                .unwrap_err()
                .contains("expected quantity")
        );
        assert_eq!(shared.lock().unwrap().production_requests.len(), 2);
    }

    #[test]
    fn suicide_unit_reaches_the_world() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(3, World(Arc::clone(&shared)));
        let kind = i32::from_be_bytes(*b"ugho");
        assert_eq!(
            host.native("SuicideUnit", &[Value::Int(4), Value::Int(kind)])
                .unwrap(),
            Value::Null
        );
        assert_eq!(shared.lock().unwrap().suicide_units, vec![(3, 4, kind)]);
        assert!(
            host.native("SuicideUnit", &[Value::Int(1)])
                .unwrap_err()
                .contains("expected count")
        );
        assert_eq!(
            host.native("TeleportCaptain", &[Value::Real(20.0), Value::Real(1000.0)])
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            shared.lock().unwrap().teleport_captains,
            vec![(3, 20.0, 1000.0)]
        );
        assert!(
            host.native(
                "TeleportCaptain",
                &[Value::Real(f32::NAN), Value::Real(1.0)],
            )
            .unwrap_err()
            .contains("finite")
        );
        assert_eq!(
            host.native("ClearCaptainTargets", &[]).unwrap(),
            Value::Null
        );
        assert_eq!(shared.lock().unwrap().cleared_captain_targets, vec![3]);
        assert_eq!(
            host.native("CaptainAttack", &[Value::Real(12.0), Value::Real(-4.0)])
                .unwrap(),
            Value::Null
        );
        let foe = Value::Handle(HandleId::new(NonZeroU64::new(9).unwrap()));
        assert_eq!(
            host.native("CaptainVsUnits", std::slice::from_ref(&foe))
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            host.native("CaptainVsPlayer", std::slice::from_ref(&foe))
                .unwrap(),
            Value::Null
        );
        let state = shared.lock().unwrap();
        assert_eq!(state.captain_attacks, vec![(3, 12.0, -4.0)]);
        assert_eq!(
            state.captain_vs,
            vec![
                (3, HandleId::new(NonZeroU64::new(9).unwrap())),
                (3, HandleId::new(NonZeroU64::new(9).unwrap()))
            ]
        );
    }

    #[test]
    fn upgrade_natives_reach_the_world_and_set_upgrade_answers_false() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(7, World(Arc::clone(&shared)));
        let upgrade = i32::from_be_bytes(*b"Rume");
        assert_eq!(
            host.native("GetUpgradeGoldCost", &[Value::Int(upgrade)])
                .unwrap(),
            Value::Int(7)
        );
        assert_eq!(
            host.native("GetUpgradeWoodCost", &[Value::Int(upgrade)])
                .unwrap(),
            Value::Int(5)
        );
        assert_eq!(
            host.native("SetUpgrade", &[Value::Int(upgrade)]).unwrap(),
            Value::Bool(false)
        );
        assert!(host.native("SetUpgrade", &[Value::Null]).is_err());
        assert!(host.native("GetUpgradeGoldCost", &[]).is_err());
        let state = shared.lock().unwrap();
        assert_eq!(
            state.upgrade_costs,
            vec![(7, upgrade, false), (7, upgrade, true)]
        );
        assert_eq!(state.upgrade_orders, vec![(7, upgrade)]);
    }

    #[test]
    fn assault_dispatch_keeps_world_owner_and_native_results() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(7, World(Arc::clone(&shared)));
        assert_eq!(host.native("InitAssault", &[]).unwrap(), Value::Null);
        assert_eq!(
            host.native(
                "AddAssault",
                &[Value::Int(2), Value::Int(i32::from_be_bytes(*b"u123"))]
            )
            .unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            host.native("CaptainIsFull", &[]).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            host.native("CaptainReadiness", &[]).unwrap(),
            Value::Int(73)
        );
        let target = HandleId::new(std::num::NonZeroU64::new(3).unwrap());
        assert_eq!(
            host.native("SuicidePlayer", &[Value::Handle(target), Value::Bool(true)])
                .unwrap(),
            Value::Bool(true)
        );
        assert!(host.native("InitAssault", &[Value::Int(1)]).is_err());
        assert!(
            host.native("SuicidePlayer", &[Value::Int(3), Value::Bool(true)])
                .is_err()
        );
        assert_eq!(
            shared.lock().unwrap().assault_calls,
            vec![
                (7, "init"),
                (7, "add"),
                (7, "full"),
                (7, "readiness"),
                (7, "launch")
            ]
        );
    }

    struct World(Arc<Mutex<State>>);

    impl AiWorld for World {
        fn ai_synchronous_depth(&self) -> Result<usize, String> {
            if self.0.lock().unwrap().map_owner {
                Ok(0)
            } else {
                Err("synthetic map callback owner is not admitted".into())
            }
        }
        fn ai_init_assault(&mut self, player: i32) -> Result<(), String> {
            self.0.lock().unwrap().assault_calls.push((player, "init"));
            Ok(())
        }
        fn ai_add_assault(
            &mut self,
            player: i32,
            _quantity: i32,
            _kind: i32,
        ) -> Result<bool, String> {
            self.0.lock().unwrap().assault_calls.push((player, "add"));
            Ok(false)
        }
        fn ai_captain_is_full(&mut self, player: i32) -> Result<bool, String> {
            self.0.lock().unwrap().assault_calls.push((player, "full"));
            Ok(false)
        }
        fn ai_captain_readiness(&mut self, player: i32) -> Result<i32, String> {
            self.0
                .lock()
                .unwrap()
                .assault_calls
                .push((player, "readiness"));
            Ok(73)
        }
        fn ai_suicide_player(
            &mut self,
            player: i32,
            _target: pcx_script::HandleId,
            _check_full: bool,
        ) -> Result<bool, String> {
            self.0
                .lock()
                .unwrap()
                .assault_calls
                .push((player, "launch"));
            Ok(true)
        }
        fn ai_suicide_unit(&mut self, player: i32, count: i32, kind: i32) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .suicide_units
                .push((player, count, kind));
            Ok(())
        }
        fn ai_teleport_captain(&mut self, player: i32, point: [f32; 2]) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .teleport_captains
                .push((player, point[0], point[1]));
            Ok(())
        }
        fn ai_clear_captain_targets(&mut self, player: i32) -> Result<(), String> {
            self.0.lock().unwrap().cleared_captain_targets.push(player);
            Ok(())
        }
        fn ai_captain_attack(&mut self, player: i32, point: [f32; 2]) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .captain_attacks
                .push((player, point[0], point[1]));
            Ok(())
        }
        fn ai_captain_vs(
            &mut self,
            player: i32,
            target: pcx_script::HandleId,
        ) -> Result<(), String> {
            self.0.lock().unwrap().captain_vs.push((player, target));
            Ok(())
        }
        fn ai_set_produce(
            &mut self,
            player: i32,
            quantity: i32,
            kind: i32,
            town: i32,
        ) -> Result<bool, String> {
            self.0
                .lock()
                .unwrap()
                .production_requests
                .push((player, quantity, kind, town));
            Ok(quantity == 2)
        }
        fn ai_return_guard_posts(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.guard_returns.push(player);
            Ok(())
        }
        fn ai_fill_guard_posts(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.guard_fills.push(player);
            Ok(())
        }
        fn ai_add_defenders(
            &mut self,
            player: i32,
            quantity: i32,
            kind: i32,
        ) -> Result<bool, String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.defender_requests.push((player, quantity, kind));
            Ok(quantity == 0)
        }
        fn ai_debug_text(&mut self) -> Result<(), String> {
            if self.0.lock().unwrap().silent_debug {
                Ok(())
            } else {
                Err("silent debug handlers are not admitted".into())
            }
        }
        fn ai_clock(&self) -> Option<f64> {
            Some(self.0.lock().unwrap().clock)
        }

        fn has_map_player_state_callbacks(&self) -> bool {
            self.0.lock().unwrap().callbacks
        }

        fn ai_upgrade_level(&mut self, _player: i32, _upgrade: i32) -> Result<i32, String> {
            Err("test world has no admitted upgrade research".into())
        }
        fn ai_upgrade_cost(
            &mut self,
            player: i32,
            upgrade: i32,
            lumber: bool,
        ) -> Result<i32, String> {
            self.0
                .lock()
                .unwrap()
                .upgrade_costs
                .push((player, upgrade, lumber));
            Ok(if lumber { 5 } else { 7 })
        }
        fn ai_set_upgrade(&mut self, player: i32, upgrade: i32) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .upgrade_orders
                .push((player, upgrade));
            Ok(())
        }
        fn ai_unit_amount(
            &mut self,
            _player: i32,
            _unit: i32,
            _column: &str,
        ) -> Result<i32, String> {
            Err("mock costs are not admitted".into())
        }
        fn ai_unit_count(&mut self, player: i32, unit: i32, done: bool) -> Result<i32, String> {
            let state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state
                .unit_counts
                .get(&(player, unit, done))
                .copied()
                .ok_or("mock unit count is not admitted".into())
        }
        fn ai_ignored_units(&mut self, player: i32, unit: i32) -> Result<i32, String> {
            let state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state
                .ignored_counts
                .get(&(player, unit))
                .copied()
                .ok_or("mock ignored count is not admitted".into())
        }
        fn ai_player_unit_type_count(
            &mut self,
            player: Option<HandleId>,
            unit: i32,
        ) -> Result<i32, String> {
            let Some(player) = player else { return Ok(0) };
            self.0
                .lock()
                .unwrap()
                .player_unit_counts
                .get(&(player, unit))
                .copied()
                .ok_or("mock explicit unit count is not admitted".into())
        }
        fn ai_activate_player(&mut self, player: i32) -> Result<bool, String> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .active
                .insert(player, false)
                .is_none())
        }
        fn ai_deactivate_player(&mut self, player: i32) -> Result<(), String> {
            if self.0.lock().unwrap().retirement_blocked {
                return Err("route retirement refused".into());
            }
            self.0.lock().unwrap().active.remove(&player);
            self.0.lock().unwrap().target_heroes.remove(&player);
            self.0.lock().unwrap().units_flee.remove(&player);
            self.0.lock().unwrap().heroes_flee.remove(&player);
            self.0.lock().unwrap().groups_flee.remove(&player);
            self.0.lock().unwrap().new_heroes.remove(&player);
            self.0.lock().unwrap().campaign_modes.remove(&player);
            self.0.lock().unwrap().replacement_counts.remove(&player);
            self.0.lock().unwrap().slow_chopping.remove(&player);
            self.0.lock().unwrap().peons_repair.remove(&player);
            self.0.lock().unwrap().town_spots.remove(&player);
            self.0.lock().unwrap().gathering.remove(&player);
            self.0.lock().unwrap().captain_creates.remove(&player);
            self.0.lock().unwrap().group_timed_life.remove(&player);
            Ok(())
        }
        fn ai_set_target_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.target_heroes.insert(player, enabled);
            Ok(())
        }
        fn ai_set_units_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.units_flee.insert(player, enabled);
            Ok(())
        }
        fn ai_set_heroes_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.heroes_flee.insert(player, enabled);
            Ok(())
        }
        fn ai_set_groups_flee(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.groups_flee.insert(player, enabled);
            Ok(())
        }
        fn ai_set_new_heroes(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.new_heroes.insert(player, enabled);
            Ok(())
        }

        fn ai_set_slow_chopping(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.slow_chopping.insert(player, enabled);
            Ok(())
        }

        fn ai_set_peons_repair(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.peons_repair.insert(player, enabled);
            Ok(())
        }

        fn ai_shift_town_spot(&mut self, player: i32, spot: [f32; 2]) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.town_spots.insert(player, spot);
            Ok(())
        }

        fn ai_set_campaign_mode(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.campaign_modes.insert(player);
            Ok(())
        }
        fn ai_set_replacement_count(&mut self, player: i32, count: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.replacement_counts.insert(player, count);
            Ok(())
        }
        fn ai_stop_gathering(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.gathering.insert(player, false);
            Ok(())
        }
        fn ai_commands_waiting(&mut self, _player: i32) -> Result<i32, String> {
            Ok(0)
        }
        fn ai_last_command(&mut self, _player: i32, native: &str) -> Result<(i32, i32), String> {
            Err(format!("{native}: this fixture queues no AI commands"))
        }
        fn ai_pop_command(&mut self, _player: i32) -> Result<(), String> {
            Err("PopLastCommand: this fixture queues no AI commands".into())
        }
        fn ai_clear_harvest(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            *state.harvest_clears.entry(player).or_default() += 1;
            Ok(())
        }

        fn ai_harvest_gold(&mut self, player: i32, town: i32, count: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.gold_requests.push((player, town, count));
            Ok(())
        }
        fn ai_harvest_wood(&mut self, player: i32, town: i32, count: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.wood_requests.push((player, town, count));
            Ok(())
        }
        fn ai_create_captains(&mut self, player: i32) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            *state.captain_creates.entry(player).or_default() += 1;
            Ok(())
        }

        fn ai_set_captain_home(
            &mut self,
            player: i32,
            selector: i32,
            home: [f32; 2],
        ) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.captain_homes.push((player, selector, home));
            Ok(())
        }

        fn ai_set_group_timed_life(&mut self, player: i32, enabled: bool) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state.group_timed_life.insert(player, enabled);
            Ok(())
        }
        fn ai_captain_group_size(&mut self, _player: i32) -> Result<i32, String> {
            Ok(0)
        }
        fn ai_captain_is_empty(&mut self, _player: i32) -> Result<bool, String> {
            Ok(true)
        }
        fn ai_captain_in_combat(&mut self, player: i32, attack: bool) -> Result<bool, String> {
            let state = self.0.lock().unwrap();
            if !state.active.contains_key(&player) {
                return Err("AI player is not active".into());
            }
            state
                .captain_combat
                .get(&(player, attack))
                .copied()
                .ok_or_else(|| "captain target is not admitted".into())
        }
    }

    impl Host for World {
        fn begin_script_call(
            &mut self,
            name: &str,
            args: &[Value],
        ) -> Result<Option<ScriptCall>, String> {
            let capture = {
                let state = self.0.lock().unwrap();
                state.map_owner && state.callbacks
            };
            if name == "SetPlayerState" && capture {
                let value = self.native(name, args)?;
                if self.0.lock().unwrap().capture_error {
                    return Err("synthetic post-write capture failure".into());
                }
                return Ok(Some(ScriptCall::Return(value)));
            }
            Ok(None)
        }
        fn native(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
            match (name, args) {
                ("GetPlayerNeutralPassive", []) => Ok(Value::Int(15)),
                ("GetPlayerNeutralAggressive", []) => Ok(Value::Int(12)),
                ("GetGameDifficulty", []) => {
                    Ok(Value::Handle(HandleId::new(NonZeroU64::new(101).unwrap())))
                }
                (name, [Value::Int(n)]) if name.starts_with("Convert") => Ok(Value::Handle(
                    HandleId::new(NonZeroU64::new((*n as u32 as u64) + 100).unwrap()),
                )),
                ("Player", [Value::Int(n)]) if *n >= 0 => Ok(Value::Handle(HandleId::new(
                    NonZeroU64::new((*n as u64) + 1).unwrap(),
                ))),
                ("GetPlayerState", [Value::Handle(player), Value::Null]) => Ok(Value::Int(
                    *self
                        .0
                        .lock()
                        .unwrap()
                        .gold
                        .get(&player.token())
                        .unwrap_or(&0),
                )),
                ("SetPlayerState", [Value::Handle(player), Value::Null, Value::Int(value)]) => {
                    self.0.lock().unwrap().gold.insert(player.token(), *value);
                    Ok(Value::Null)
                }
                _ => Err(format!("test world does not admit {name}")),
            }
        }
    }

    const COMMON: &str = "type agent extends handle\ntype player extends agent\ntype playerstate extends handle\nnative Player takes integer number returns player\nnative GetPlayerState takes player whichPlayer, playerstate whichState returns integer\nnative SetPlayerState takes player whichPlayer, playerstate whichState, integer value returns nothing\n";
    const AI_COMMON: &str = "native GetAiPlayer takes nothing returns integer\nnative Sleep takes real seconds returns nothing\nnative StartThread takes code callback returns nothing\nnative GetUpgradeLevel takes integer id returns integer\nnative GetUnitGoldCost takes integer unitid returns integer\nnative GetUnitWoodCost takes integer unitid returns integer\n";

    fn program(label: &str, source: &str) -> Arc<MapScripts> {
        program_with_ai_common(label, source, AI_COMMON)
    }

    fn program_with_ai_common(label: &str, source: &str, ai_common: &str) -> Arc<MapScripts> {
        program_with_sources(label, source, COMMON, ai_common)
    }

    fn program_with_sources(
        label: &str,
        source: &str,
        common: &str,
        ai_common: &str,
    ) -> Arc<MapScripts> {
        Arc::new(
            MapScripts::compile(
                AssetIdentity {
                    edition: "synthetic".into(),
                    version: "ai-world".into(),
                    source: label.into(),
                },
                ScriptAsset {
                    label: "synthetic:common",
                    bytes: common.as_bytes(),
                },
                ScriptAsset {
                    label: "synthetic:common-ai",
                    bytes: ai_common.as_bytes(),
                },
                ScriptAsset {
                    label,
                    bytes: source.as_bytes(),
                },
                None,
            )
            .unwrap(),
        )
    }

    const AI_TARGET: &str = "native SetTargetHeroes takes boolean flag returns nothing\n";
    const AI_FLEE: &str = "native SetUnitsFlee takes boolean flag returns nothing\n";
    const AI_HERO_FLEE: &str = "native SetHeroesFlee takes boolean flag returns nothing\n";
    const AI_GROUP_FLEE: &str = "native SetGroupsFlee takes boolean flag returns nothing\n";
    const AI_NEW_HEROES: &str = "native SetNewHeroes takes boolean flag returns nothing\n";
    const AI_SLOW_CHOPPING: &str = "native SetSlowChopping takes boolean flag returns nothing\n";
    const AI_GATHERING: &str = "native StopGathering takes nothing returns nothing\n";
    const AI_CAPTAINS: &str = "native CreateCaptains takes nothing returns nothing\nnative SetCaptainHome takes integer which, real x, real y returns nothing\n";

    #[test]
    fn ai_source_pin_survives_loader_refresh_and_owns_the_resumed_error_context() {
        let original = program(
            "original:selected-script.ai",
            "globals\ninteger marker=111\nendglobals\nfunction main takes nothing returns nothing\ncall Sleep(1.0)\ncall GetPlayerState(null,null)\nendfunction\n",
        );
        let replacement = program(
            "replacement:selected-script.ai",
            "globals\ninteger marker=222\nendglobals\nfunction main takes nothing returns nothing\ncall Sleep(1.0)\nendfunction\n",
        );
        assert_ne!(
            original.source_fingerprint(),
            replacement.source_fingerprint()
        );
        let mut runtime = Runtime::<World>::default();
        let script = Arc::clone(&original);
        runtime.set_loader(move |path| {
            assert_eq!(path, "ai/original.ai");
            Ok(Arc::clone(&script))
        });
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "AI\\Original.AI").unwrap();
        let script = Arc::clone(&replacement);
        runtime.set_loader(move |path| {
            assert_eq!(path, "ai/replacement.ai");
            Ok(Arc::clone(&script))
        });
        runtime.start(&mut world, 1, "ignored.ai").unwrap();
        runtime.start(&mut world, 2, "AI/Replacement.ai").unwrap();
        for (player, expected, path, marker) in [
            (1, &original, "ai/original.ai", 111),
            (2, &replacement, "ai/replacement.ai", 222),
        ] {
            let vm = runtime.active.get_mut(&player).unwrap();
            let source = vm.host().source.as_ref().unwrap();
            assert_eq!(source.requested.as_str(), path);
            assert!(Arc::ptr_eq(&source.scripts, expected));
            assert_eq!(vm.global("marker"), Value::Int(marker));
        }
        shared.lock().unwrap().clock = 1.;
        let (_, player, ticket) = runtime.next_wake(1.).unwrap();
        assert_eq!(player, 1);
        let error = runtime.resume(&mut world, player, ticket).unwrap_err();
        assert!(error.contains("ai/original.ai"), "{error}");
        assert!(error.contains("original:selected-script.ai:6:1"), "{error}");
        assert!(!error.contains("replacement:selected-script.ai"), "{error}");
        assert!(world.is_some());
        assert!(!runtime.active.contains_key(&1));
        let (_, player, ticket) = runtime.next_wake(1.).unwrap();
        assert_eq!(player, 2);
        runtime.resume(&mut world, player, ticket).unwrap();
        assert_eq!(runtime.global(2, "marker"), Some(Value::Int(222)));
    }

    #[test]
    fn ai_source_pin_precedes_global_initializers_and_returns_the_world_on_failure() {
        let script = program(
            "selected:initializer.ai",
            "globals\ninteger INITIAL=GetPlayerState(null,null)\nendglobals\nfunction main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,73)\nendfunction\n",
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "AI/Initial.AI").unwrap_err();
        assert!(error.contains("ai/initial.ai"), "{error}");
        assert!(error.contains("selected:initializer.ai:2:17"), "{error}");
        assert!(world.is_some());
        assert!(runtime.active.is_empty());
        assert!(shared.lock().unwrap().gold.is_empty());
        assert!(shared.lock().unwrap().active.is_empty());
    }

    mod checkpoint_tests {
        include!("campaign_ai_checkpoint_tests.rs");
    }

    #[test]
    fn hero_flee_flags_follow_each_ai_context_across_sleep() {
        let script = program_with_ai_common(
            "synthetic:hero-flee.ai",
            "function main takes nothing returns nothing\ncall SetHeroesFlee(GetAiPlayer() == 2)\ncall Sleep(0.25)\ncall SetHeroesFlee(GetAiPlayer() != 2)\nendfunction\n",
            &format!("{AI_COMMON}{AI_HERO_FLEE}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "hero-flee.ai").unwrap();
        }
        assert_eq!(
            shared.lock().unwrap().heroes_flee,
            [(1, false), (2, true)].into()
        );
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(
            shared.lock().unwrap().heroes_flee,
            [(1, true), (2, false)].into()
        );
        assert!(world.is_some());
    }

    #[test]
    fn malformed_hero_flee_abi_refuses_before_any_world_write() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\ncall SetHeroesFlee(true)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_HERO_FLEE.replace("boolean flag", "integer flag")
                ),
            ),
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_HERO_FLEE.replace("returns nothing", "returns integer")
                ),
            ),
            (COMMON.into(), format!("{AI_COMMON}constant {AI_HERO_FLEE}")),
            (format!("{COMMON}{AI_HERO_FLEE}"), AI_COMMON.into()),
        ] {
            let script = program_with_sources("synthetic:hero-flee.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "hero-flee.ai").unwrap_err();
            assert!(error.contains("SetHeroesFlee"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.heroes_flee.is_empty());
            assert!(state.gold.is_empty());
            assert!(world.is_some());
        }
    }

    #[test]
    fn hero_flee_native_refuses_bad_arguments_and_failed_main_retires_flag() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            assert!(host.native("SetHeroesFlee", &args).is_err());
            assert!(shared.lock().unwrap().heroes_flee.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:hero-flee.ai",
            "function main takes nothing returns nothing\ncall SetHeroesFlee(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_HERO_FLEE}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(runtime.start(&mut world, 1, "hero-flee.ai").is_err());
        assert!(shared.lock().unwrap().heroes_flee.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn group_flee_state_is_per_player_before_and_after_captain_creation() {
        let script = program_with_ai_common(
            "synthetic:group-flee.ai",
            "function main takes nothing returns nothing\ncall SetGroupsFlee(GetAiPlayer() == 2)\ncall CreateCaptains()\ncall SetCaptainHome(1, 10.0, 20.0)\ncall Sleep(0.25)\ncall SetGroupsFlee(GetAiPlayer() != 2)\nendfunction\n",
            &format!("{AI_COMMON}{AI_GROUP_FLEE}{AI_CAPTAINS}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "group-flee.ai").unwrap();
        }
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.groups_flee, [(1, false), (2, true)].into());
            assert_eq!(state.captain_creates, [(1, 1), (2, 1)].into());
            assert_eq!(
                state.captain_homes,
                vec![(1, 1, [10.0, 20.0]), (2, 1, [10.0, 20.0])]
            );
            assert!(state.units_flee.is_empty());
            assert!(state.heroes_flee.is_empty());
        }
        let remaining_loads = runtime.remaining_loads;
        runtime.start(&mut world, 1, "ignored.ai").unwrap();
        assert_eq!(runtime.remaining_loads, remaining_loads);
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        let state = shared.lock().unwrap();
        assert_eq!(state.groups_flee, [(1, true), (2, false)].into());
        assert_eq!(state.captain_creates, [(1, 1), (2, 1)].into());
        assert_eq!(
            state.captain_homes,
            vec![(1, 1, [10.0, 20.0]), (2, 1, [10.0, 20.0])]
        );
        assert!(world.is_some());
    }

    #[test]
    fn group_flee_abi_and_bad_calls_refuse_before_world_mutation() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\ncall SetGroupsFlee(true)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_GROUP_FLEE.replace("boolean flag", "integer flag")
                ),
            ),
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_GROUP_FLEE.replace("returns nothing", "returns integer")
                ),
            ),
            (
                COMMON.into(),
                format!("{AI_COMMON}constant {AI_GROUP_FLEE}"),
            ),
            (format!("{COMMON}{AI_GROUP_FLEE}"), AI_COMMON.into()),
        ] {
            let script = program_with_sources("synthetic:group-flee.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "group-flee.ai").unwrap_err();
            assert!(error.contains("SetGroupsFlee"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.groups_flee.is_empty());
            assert!(state.gold.is_empty());
            assert!(world.is_some());
        }

        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            assert!(host.native("SetGroupsFlee", &args).is_err());
            assert!(shared.lock().unwrap().groups_flee.is_empty());
        }
    }

    #[test]
    fn failed_ai_start_retires_only_its_group_flee_state() {
        let peer = program_with_ai_common(
            "synthetic:peer.ai",
            "function main takes nothing returns nothing\ncall SetGroupsFlee(false)\ncall Sleep(1.0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_GROUP_FLEE}"),
        );
        let failing = program_with_ai_common(
            "synthetic:fail.ai",
            "function main takes nothing returns nothing\ncall SetGroupsFlee(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_GROUP_FLEE}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |name| {
            Ok(if name == "peer.ai" {
                Arc::clone(&peer)
            } else {
                Arc::clone(&failing)
            })
        });
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 2, "peer.ai").unwrap();
        assert!(runtime.start(&mut world, 1, "fail.ai").is_err());
        let state = shared.lock().unwrap();
        assert_eq!(state.groups_flee, [(2, false)].into());
        assert!(state.active.contains_key(&2));
        assert!(!state.active.contains_key(&1));
        assert!(world.is_some());
    }

    #[test]
    fn refused_retirement_keeps_the_vm_and_world_until_a_retry_succeeds() {
        let failing = program_with_ai_common(
            "synthetic:retire.ai",
            "function main takes nothing returns nothing\ncall SetGroupsFlee(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_GROUP_FLEE}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&failing)));
        let shared = Arc::new(Mutex::new(State {
            retirement_blocked: true,
            ..State::default()
        }));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "retire.ai").unwrap_err();
        assert!(error.contains("retirement"), "{error}");
        assert!(runtime.active.contains_key(&1));
        assert!(runtime.pending_retirement.contains(&1));
        assert!(world.is_some());
        assert_eq!(shared.lock().unwrap().groups_flee.get(&1), Some(&true));
        shared.lock().unwrap().retirement_blocked = false;
        let error = runtime.start(&mut world, 1, "retire.ai").unwrap_err();
        assert!(error.contains("failed context retired"), "{error}");
        assert!(!runtime.active.contains_key(&1));
        assert!(runtime.pending_retirement.is_empty());
        assert!(!shared.lock().unwrap().active.contains_key(&1));
        assert!(world.is_some());
    }

    #[test]
    fn captain_natives_keep_ai_players_and_sleeping_calls_separate() {
        let script = program_with_ai_common(
            "synthetic:captain.ai",
            "function main takes nothing returns nothing\ncall CreateCaptains()\ncall SetCaptainHome(3, 24.0, 32.0)\ncall Sleep(0.25)\ncall SetCaptainHome(1, 48.0, 64.0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_CAPTAINS}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "captain.ai").unwrap();
        runtime.start(&mut world, 2, "captain.ai").unwrap();
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.captain_creates.get(&1), Some(&1));
            assert_eq!(state.captain_creates.get(&2), Some(&1));
            assert_eq!(
                state.captain_homes,
                vec![(1, 3, [24., 32.]), (2, 3, [24., 32.])]
            );
        }
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(
            shared.lock().unwrap().captain_homes,
            vec![
                (1, 3, [24., 32.]),
                (2, 3, [24., 32.]),
                (1, 1, [48., 64.]),
                (2, 1, [48., 64.]),
            ]
        );
        assert!(world.is_some());
    }

    #[test]
    fn shift_town_spot_accepts_real_real_and_rejects_wrong_signature() {
        let good = program_with_ai_common(
            "synthetic:shift.ai",
            "function main takes nothing returns nothing\ncall ShiftTownSpot(128.0, -256.0)\nendfunction\n",
            &format!("{AI_COMMON}native ShiftTownSpot takes real x, real y returns nothing\n"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&good)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "shift.ai").unwrap();
        assert_eq!(
            shared.lock().unwrap().town_spots.get(&1),
            Some(&[128.0, -256.0])
        );

        let bad = program_with_ai_common(
            "synthetic:shift-bad.ai",
            "function main takes nothing returns nothing\nendfunction\n",
            &format!("{AI_COMMON}native ShiftTownSpot takes boolean state returns nothing\n"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&bad)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "shift-bad.ai").unwrap_err();
        assert!(error.contains("ShiftTownSpot"), "{error}");
    }

    #[test]
    fn captain_abi_refuses_before_globals_touch_the_world() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\nendfunction\n";
        for bad in [
            "native CreateCaptains takes nothing returns integer\n",
            "native CreateCaptains takes integer n returns nothing\n",
            "native SetCaptainHome takes integer which, real x, real y returns integer\n",
            "native SetCaptainHome takes integer which, integer x, real y returns nothing\n",
        ] {
            let script =
                program_with_ai_common("synthetic:captain.ai", body, &format!("{AI_COMMON}{bad}"));
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "captain.ai").unwrap_err();
            assert!(error.contains("Captain"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.gold.is_empty());
            assert!(state.captain_creates.is_empty());
            assert!(state.captain_homes.is_empty());
            assert!(world.is_some());
        }
        let script = program_with_sources(
            "synthetic:captain.ai",
            body,
            &format!("{COMMON}native CreateCaptains takes nothing returns nothing\n"),
            AI_COMMON,
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "captain.ai").unwrap_err();
        assert!(error.contains("CreateCaptains"), "{error}");
        assert!(shared.lock().unwrap().gold.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn clear_harvest_validates_owned_abi_and_dispatches_across_sleep() {
        let declaration = "native ClearHarvestAI takes nothing returns nothing\n";
        for (common, ai_common) in [
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("returns nothing", "returns integer")
                ),
            ),
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("takes nothing", "takes integer value")
                ),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}constant {declaration}"),
            ),
            (format!("{COMMON}{declaration}"), AI_COMMON.to_string()),
            (
                format!("{COMMON}{declaration}"),
                format!("{AI_COMMON}{declaration}"),
            ),
        ] {
            let script = program_with_sources(
                "synthetic:harvest.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &common,
                &ai_common,
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let state = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&state)));
            let error = runtime.start(&mut world, 1, "harvest.ai").unwrap_err();
            assert!(error.contains("ClearHarvestAI"), "{error}");
            assert!(state.lock().unwrap().gold.is_empty());
            assert!(state.lock().unwrap().active.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:harvest.ai",
            "function main takes nothing returns nothing\ncall ClearHarvestAI()\ncall Sleep(0.25)\ncall ClearHarvestAI()\nendfunction\n",
            &format!("{AI_COMMON}{declaration}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let state = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&state)));
        runtime.start(&mut world, 1, "harvest.ai").unwrap();
        runtime.start(&mut world, 2, "harvest.ai").unwrap();
        assert_eq!(
            state.lock().unwrap().harvest_clears,
            [(1, 1), (2, 1)].into()
        );
        state.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(
            state.lock().unwrap().harvest_clears,
            [(1, 2), (2, 2)].into()
        );
        let mut host = AiHost::new(1, world.take().unwrap());
        for args in [
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(false)],
        ] {
            assert!(host.native("ClearHarvestAI", &args).is_err());
        }
        assert_eq!(
            state.lock().unwrap().harvest_clears,
            [(1, 2), (2, 2)].into()
        );
    }

    #[test]
    fn defenders_validate_owned_abi_and_forward_each_players_request_after_sleep() {
        let declaration = "native AddDefenders takes integer qty, integer id returns boolean\n";
        for (common, ai_common) in [
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("returns boolean", "returns integer")
                ),
            ),
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("integer qty", "real qty")
                ),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}constant {declaration}"),
            ),
            (format!("{COMMON}{declaration}"), AI_COMMON.to_string()),
        ] {
            let script = program_with_sources(
                "synthetic:defenders.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &common,
                &ai_common,
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let state = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&state)));
            assert!(
                runtime
                    .start(&mut world, 1, "defenders.ai")
                    .unwrap_err()
                    .contains("AddDefenders")
            );
            assert!(state.lock().unwrap().active.is_empty());
            assert!(state.lock().unwrap().gold.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:defenders.ai",
            "function main takes nothing returns nothing\nif AddDefenders(0,'x001') then\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendif\ncall Sleep(0.25)\nif not AddDefenders(2,'x002') then\ncall SetPlayerState(Player(GetAiPlayer()),null,29)\nendif\nendfunction\n",
            &format!("{AI_COMMON}{declaration}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let state = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&state)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "defenders.ai").unwrap();
        }
        assert_eq!(state.lock().unwrap().gold, [(2, 17), (3, 17)].into());
        state.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(state.lock().unwrap().gold, [(2, 29), (3, 29)].into());
        assert_eq!(
            state.lock().unwrap().defender_requests,
            vec![
                (1, 0, i32::from_be_bytes(*b"x001")),
                (2, 0, i32::from_be_bytes(*b"x001")),
                (1, 2, i32::from_be_bytes(*b"x002")),
                (2, 2, i32::from_be_bytes(*b"x002"))
            ]
        );
        let mut host = AiHost::new(1, world.take().unwrap());
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Int(1), Value::Bool(false)],
            vec![Value::Real(1.), Value::Int(1)],
        ] {
            assert!(host.native("AddDefenders", &args).is_err());
        }
        assert_eq!(state.lock().unwrap().defender_requests.len(), 4);
    }

    #[test]
    fn captain_combat_uses_the_owned_boolean_contract_and_keeps_player_targets_separate() {
        let declaration = "native CaptainInCombat takes boolean attack returns boolean\n";
        for (common, ai_common) in [
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("returns boolean", "returns integer")
                ),
            ),
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("takes boolean attack", "takes nothing")
                ),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}constant {declaration}"),
            ),
            (format!("{COMMON}{declaration}"), AI_COMMON.to_string()),
            (
                format!("{COMMON}{declaration}"),
                format!("{AI_COMMON}{declaration}"),
            ),
        ] {
            let script = program_with_sources(
                "synthetic:captain-query.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &common,
                &ai_common,
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let state = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&state)));
            assert!(
                runtime
                    .start(&mut world, 1, "captain-query.ai")
                    .unwrap_err()
                    .contains("CaptainInCombat")
            );
            assert!(state.lock().unwrap().active.is_empty());
            assert!(state.lock().unwrap().gold.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:captain-query.ai",
            "function query takes nothing returns nothing\nif CaptainInCombat(true) then\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nelse\ncall SetPlayerState(Player(GetAiPlayer()),null,29)\nendif\nif CaptainInCombat(false) == CaptainInCombat(true) then\ncall SetPlayerState(Player(GetAiPlayer()),null,-1)\nendif\nendfunction\nfunction main takes nothing returns nothing\ncall query()\ncall Sleep(0.25)\ncall query()\nendfunction\n",
            &format!("{AI_COMMON}{declaration}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let state = Arc::new(Mutex::new(State::default()));
        state.lock().unwrap().captain_combat = [
            ((1, true), true),
            ((1, false), false),
            ((2, true), false),
            ((2, false), true),
        ]
        .into();
        let mut world = Some(World(Arc::clone(&state)));
        runtime.start(&mut world, 1, "captain-query.ai").unwrap();
        runtime.start(&mut world, 2, "captain-query.ai").unwrap();
        assert_eq!(state.lock().unwrap().gold, [(2, 17), (3, 29)].into());
        {
            let mut state = state.lock().unwrap();
            for value in state.captain_combat.values_mut() {
                *value = !*value;
            }
            state.clock = 0.25;
        }
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(state.lock().unwrap().gold, [(2, 29), (3, 17)].into());
        let mut host = AiHost::new(1, world.take().unwrap());
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            assert!(host.native("CaptainInCombat", &args).is_err());
        }
        assert_eq!(state.lock().unwrap().gold, [(2, 29), (3, 17)].into());
    }

    #[test]
    fn harvest_gold_requires_owned_integer_abi_and_forwards_player_across_sleep() {
        check_harvest_abi_and_forwarding("HarvestGold");
    }

    #[test]
    fn harvest_wood_requires_owned_integer_abi_and_forwards_player_across_sleep() {
        check_harvest_abi_and_forwarding("HarvestWood");
    }

    fn check_harvest_abi_and_forwarding(name: &str) {
        let declaration =
            format!("native {name} takes integer town, integer count returns nothing\n");
        for (common, ai_common) in [
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("returns nothing", "returns integer")
                ),
            ),
            (
                COMMON.to_string(),
                format!(
                    "{AI_COMMON}{}",
                    declaration.replace("integer count", "boolean count")
                ),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}constant {declaration}"),
            ),
            (format!("{COMMON}{declaration}"), AI_COMMON.to_string()),
            (
                format!("{COMMON}{declaration}"),
                format!("{AI_COMMON}{declaration}"),
            ),
        ] {
            let script = program_with_sources(
                "synthetic:gold.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &common,
                &ai_common,
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let state = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&state)));
            assert!(
                runtime
                    .start(&mut world, 1, "gold.ai")
                    .unwrap_err()
                    .contains(name)
            );
            assert!(state.lock().unwrap().active.is_empty());
            assert!(state.lock().unwrap().gold.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:gold.ai",
            &format!(
                "function main takes nothing returns nothing\ncall {name}(7,-13)\ncall Sleep(0.25)\ncall {name}(9,17)\nendfunction\n"
            ),
            &format!("{AI_COMMON}{declaration}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let state = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&state)));
        runtime.start(&mut world, 1, "gold.ai").unwrap();
        runtime.start(&mut world, 2, "gold.ai").unwrap();
        state.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        let requests = |state: &State| {
            if name == "HarvestGold" {
                state.gold_requests.clone()
            } else {
                state.wood_requests.clone()
            }
        };
        assert_eq!(
            requests(&state.lock().unwrap()),
            [(1, 7, -13), (2, 7, -13), (1, 9, 17), (2, 9, 17)]
        );
        let mut host = AiHost::new(1, world.take().unwrap());
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Int(1), Value::Bool(false)],
            vec![Value::Real(1.0), Value::Int(1)],
        ] {
            assert!(host.native(name, &args).is_err());
        }
        assert_eq!(requests(&state.lock().unwrap()).len(), 4);
    }

    #[test]
    fn gathering_uses_active_player_and_keeps_sleeping_context() {
        let script = program_with_ai_common(
            "synthetic:gather.ai",
            "function main takes nothing returns nothing\ncall StopGathering()\ncall Sleep(0.25)\ncall StopGathering()\nendfunction\n",
            &format!("{AI_COMMON}{AI_GATHERING}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "gather.ai").unwrap();
        runtime.start(&mut world, 2, "gather.ai").unwrap();
        assert_eq!(
            shared.lock().unwrap().gathering,
            [(1, false), (2, false)].into()
        );
        let remaining = runtime.remaining_loads;
        runtime.start(&mut world, 1, "again.ai").unwrap();
        assert_eq!(runtime.remaining_loads, remaining);
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(
            shared.lock().unwrap().gathering,
            [(1, false), (2, false)].into()
        );
        assert!(world.is_some());
    }

    #[test]
    fn gathering_abi_refuses_before_world_writes() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.to_string(),
                format!("{AI_COMMON}native StopGathering takes nothing returns integer\n"),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}native StopGathering takes integer flag returns nothing\n"),
            ),
            (
                COMMON.to_string(),
                format!("{AI_COMMON}constant {AI_GATHERING}"),
            ),
            (format!("{COMMON}{AI_GATHERING}"), AI_COMMON.to_string()),
        ] {
            let script = program_with_sources("synthetic:gather.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "gather.ai").unwrap_err();
            assert!(error.contains("StopGathering"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.gold.is_empty());
            assert!(state.gathering.is_empty());
            assert!(world.is_some());
        }
    }

    #[test]
    fn gathering_dispatch_rejects_arguments_and_failed_start_retires_state() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [vec![Value::Null], vec![Value::Bool(false)]] {
            assert!(host.native("StopGathering", &args).is_err());
            assert!(shared.lock().unwrap().gathering.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:gather.ai",
            "function main takes nothing returns nothing\ncall StopGathering()\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_GATHERING}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(runtime.start(&mut world, 1, "gather.ai").is_err());
        let state = shared.lock().unwrap();
        assert!(state.active.is_empty());
        assert!(state.gathering.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn flee_flags_use_each_ai_player_and_wake_without_changing_targeting_flags() {
        let ai_common = format!("{AI_COMMON}{AI_TARGET}{AI_FLEE}");
        let script = program_with_ai_common(
            "synthetic:flee.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(GetAiPlayer() == 2)\ncall SetUnitsFlee(GetAiPlayer() == 1)\ncall Sleep(0.25)\ncall SetUnitsFlee(GetAiPlayer() != 1)\nendfunction\n",
            &ai_common,
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "flee.ai").unwrap();
        }
        let loads = runtime.remaining_loads;
        runtime.start(&mut world, 1, "other.ai").unwrap();
        assert_eq!(runtime.remaining_loads, loads);
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.units_flee, [(1, true), (2, false)].into());
            assert_eq!(state.target_heroes, [(1, false), (2, true)].into());
        }
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        let state = shared.lock().unwrap();
        assert_eq!(state.units_flee, [(1, false), (2, true)].into());
        assert_eq!(state.target_heroes, [(1, false), (2, true)].into());
        assert!(world.is_some());
    }

    #[test]
    fn malformed_flee_declarations_refuse_before_activation_or_main_writes() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\ncall SetUnitsFlee(true)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_FLEE.replace("boolean flag", "integer flag")
                ),
            ),
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_FLEE.replace("returns nothing", "returns integer")
                ),
            ),
            (COMMON.into(), format!("{AI_COMMON}constant {AI_FLEE}")),
            (format!("{COMMON}{AI_FLEE}"), AI_COMMON.into()),
        ] {
            let script = program_with_sources("synthetic:flee.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "flee.ai").unwrap_err();
            assert!(error.contains("SetUnitsFlee"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.units_flee.is_empty());
            assert!(state.gold.is_empty());
            assert!(world.is_some());
        }
    }

    #[test]
    fn flee_dispatch_refuses_bad_arguments_and_failed_main_retires_both_flags() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            let error = host.native("SetUnitsFlee", &args).unwrap_err();
            assert!(error.contains("SetUnitsFlee"), "{error}");
            assert!(shared.lock().unwrap().units_flee.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:flee.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\ncall SetUnitsFlee(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_TARGET}{AI_FLEE}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(runtime.start(&mut world, 1, "flee.ai").is_err());
        let state = shared.lock().unwrap();
        assert!(state.active.is_empty());
        assert!(state.target_heroes.is_empty());
        assert!(state.units_flee.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn new_heroes_flags_use_each_ai_player_and_wake_without_changing_other_flags() {
        let ai_common = format!("{AI_COMMON}{AI_TARGET}{AI_NEW_HEROES}");
        let script = program_with_ai_common(
            "synthetic:new-heroes.ai",
            "function main takes nothing returns nothing\ncall SetNewHeroes(GetAiPlayer() == 2)\ncall SetTargetHeroes(GetAiPlayer() == 1)\ncall Sleep(0.25)\ncall SetNewHeroes(GetAiPlayer() != 2)\nendfunction\n",
            &ai_common,
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "new-heroes.ai").unwrap();
        }
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.new_heroes, [(1, false), (2, true)].into());
            assert_eq!(state.target_heroes, [(1, true), (2, false)].into());
            assert!(state.units_flee.is_empty());
        }
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        let state = shared.lock().unwrap();
        assert_eq!(state.new_heroes, [(1, true), (2, false)].into());
        assert_eq!(state.target_heroes, [(1, true), (2, false)].into());
        assert!(state.units_flee.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn campaign_mode_is_owned_by_each_program_and_survives_sleep() {
        let script = program_with_ai_common(
            "synthetic:mode.ai",
            "function main takes nothing returns nothing\nif GetAiPlayer() == 1 then\ncall SetCampaignAI()\nendif\ncall Sleep(0.25)\ncall SetCampaignAI()\nendfunction\n",
            &format!("{AI_COMMON}native SetCampaignAI takes nothing returns nothing\n"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "mode.ai").unwrap();
        }
        assert_eq!(shared.lock().unwrap().campaign_modes, [1].into());
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(shared.lock().unwrap().campaign_modes, [1, 2].into());
        assert!(world.is_some());
    }

    #[test]
    fn campaign_mode_abi_refuses_before_main_and_arguments_do_not_write() {
        for declaration in [
            "native SetCampaignAI takes integer mode returns nothing\n",
            "native SetCampaignAI takes nothing returns boolean\n",
            "constant native SetCampaignAI takes nothing returns nothing\n",
        ] {
            let script = program_with_ai_common(
                "synthetic:mode.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &format!("{AI_COMMON}{declaration}"),
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "mode.ai").unwrap_err();
            assert!(error.contains("SetCampaignAI"), "{error}");
            assert!(shared.lock().unwrap().gold.is_empty());
            assert!(shared.lock().unwrap().active.is_empty());
        }
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        assert!(host.native("SetCampaignAI", &[]).is_err());
        shared.lock().unwrap().active.insert(1, false);
        assert!(host.native("SetCampaignAI", &[Value::Bool(true)]).is_err());
        assert!(shared.lock().unwrap().campaign_modes.is_empty());
        assert_eq!(host.native("SetCampaignAI", &[]).unwrap(), Value::Null);
        assert_eq!(shared.lock().unwrap().campaign_modes, [1].into());
    }

    #[test]
    fn replacement_counts_are_program_local_and_survive_sleep_and_repeat_start() {
        let script = program_with_ai_common(
            "synthetic:replacements.ai",
            "function main takes nothing returns nothing\ncall SetReplacementCount(GetAiPlayer()*17)\ncall Sleep(0.25)\ncall SetReplacementCount(-GetAiPlayer()*29)\nendfunction\n",
            &format!("{AI_COMMON}native SetReplacementCount takes integer count returns nothing\n"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime
                .start(&mut world, player, "replacements.ai")
                .unwrap();
        }
        assert_eq!(
            shared.lock().unwrap().replacement_counts,
            [(1, 17), (2, 34)].into()
        );
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        runtime.start(&mut world, 1, "replacements.ai").unwrap();
        assert_eq!(
            shared.lock().unwrap().replacement_counts,
            [(1, -29), (2, -58)].into()
        );
        assert!(world.is_some());
    }

    #[test]
    fn guard_post_calls_use_each_owned_player_and_check_their_abi_before_main() {
        let script = program_with_ai_common(
            "synthetic:fill.ai",
            "function main takes nothing returns nothing\ncall FillGuardPosts()\ncall ReturnGuardPosts()\ncall Sleep(0.25)\ncall FillGuardPosts()\ncall ReturnGuardPosts()\nendfunction\n",
            &format!(
                "{AI_COMMON}native FillGuardPosts takes nothing returns nothing\nnative ReturnGuardPosts takes nothing returns nothing\n"
            ),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime.start(&mut world, player, "fill.ai").unwrap();
        }
        assert_eq!(shared.lock().unwrap().guard_fills, [1, 2]);
        assert_eq!(shared.lock().unwrap().guard_returns, [1, 2]);
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(shared.lock().unwrap().guard_fills, [1, 2, 1, 2]);
        assert_eq!(shared.lock().unwrap().guard_returns, [1, 2, 1, 2]);
        for declaration in [
            "native FillGuardPosts takes integer n returns nothing\n",
            "native FillGuardPosts takes nothing returns integer\n",
            "constant native FillGuardPosts takes nothing returns nothing\n",
            "native ReturnGuardPosts takes integer n returns nothing\n",
            "native ReturnGuardPosts takes nothing returns integer\n",
            "constant native ReturnGuardPosts takes nothing returns nothing\n",
        ] {
            let script = program_with_ai_common(
                "synthetic:bad-fill.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &format!("{AI_COMMON}{declaration}"),
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            assert!(
                runtime
                    .start(&mut world, 1, "bad-fill.ai")
                    .unwrap_err()
                    .contains("GuardPosts")
            );
            assert!(shared.lock().unwrap().gold.is_empty());
            assert!(shared.lock().unwrap().active.is_empty());
        }
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        assert!(host.native("FillGuardPosts", &[Value::Int(1)]).is_err());
        assert!(host.native("FillGuardPosts", &[]).is_err());
        assert!(host.native("ReturnGuardPosts", &[Value::Int(1)]).is_err());
        assert!(host.native("ReturnGuardPosts", &[]).is_err());
    }

    #[test]
    fn unit_count_dispatch_preserves_owner_and_completion_mode() {
        let shared = Arc::new(Mutex::new(State::default()));
        let explicit = HandleId::new(NonZeroU64::new(99).unwrap());
        {
            let mut state = shared.lock().unwrap();
            state.unit_counts = [((1, 17, false), 9), ((1, 17, true), 3)].into();
            state.ignored_counts.insert((1, 17), 2);
            state.player_unit_counts.insert((explicit, 17), 5);
        }
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        assert!(host.native("GetUnitCount", &[Value::Int(17)]).is_err());
        assert!(host.native("IgnoredUnits", &[Value::Int(17)]).is_err());
        shared.lock().unwrap().active.insert(1, false);
        assert_eq!(
            host.native("IgnoredUnits", &[Value::Int(17)]).unwrap(),
            Value::Int(2)
        );
        assert_eq!(
            host.native("GetUnitCount", &[Value::Int(17)]).unwrap(),
            Value::Int(9)
        );
        assert_eq!(
            host.native("GetUnitCountDone", &[Value::Int(17)]).unwrap(),
            Value::Int(3)
        );
        assert_eq!(
            host.native(
                "GetPlayerUnitTypeCount",
                &[Value::Handle(explicit), Value::Int(17)]
            )
            .unwrap(),
            Value::Int(5)
        );
        assert_eq!(
            host.native("GetPlayerUnitTypeCount", &[Value::Null, Value::Int(17)])
                .unwrap(),
            Value::Int(0)
        );
        for name in ["GetUnitCount", "GetUnitCountDone", "IgnoredUnits"] {
            for args in [
                vec![],
                vec![Value::Bool(true)],
                vec![Value::Int(17), Value::Int(17)],
            ] {
                assert!(host.native(name, &args).is_err());
            }
        }
        for args in [
            vec![Value::Int(17)],
            vec![Value::Int(1), Value::Int(17)],
            vec![Value::Handle(explicit), Value::Real(17.)],
        ] {
            assert!(host.native("GetPlayerUnitTypeCount", &args).is_err());
        }
        assert_eq!(
            shared.lock().unwrap().unit_counts,
            [((1, 17, false), 9), ((1, 17, true), 3)].into()
        );
    }

    #[test]
    fn unit_count_declarations_are_checked_before_activation_or_world_writes() {
        for (name, params) in [
            ("GetUnitCount", "integer unitid"),
            ("GetUnitCountDone", "integer unitid"),
            ("GetUnitBuildTime", "integer unitid"),
            ("IgnoredUnits", "integer unitid"),
            ("GetPlayerUnitTypeCount", "player owner, integer unitid"),
        ] {
            for (common, ai_common) in [
                (
                    COMMON.to_owned(),
                    format!("{AI_COMMON}native {name} takes {params} returns boolean\n"),
                ),
                (
                    COMMON.to_owned(),
                    format!("{AI_COMMON}constant native {name} takes {params} returns integer\n"),
                ),
                (
                    COMMON.to_owned(),
                    format!("{AI_COMMON}native {name} takes nothing returns integer\n"),
                ),
                (
                    format!("{COMMON}native {name} takes {params} returns integer\n"),
                    AI_COMMON.to_owned(),
                ),
                (
                    format!("{COMMON}native {name} takes {params} returns integer\n"),
                    format!("{AI_COMMON}native {name} takes {params} returns integer\n"),
                ),
            ] {
                let script = program_with_sources(
                    "synthetic:count.ai",
                    "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                    &common,
                    &ai_common,
                );
                let mut runtime = Runtime::<World>::default();
                runtime.set_loader(move |_| Ok(Arc::clone(&script)));
                let shared = Arc::new(Mutex::new(State::default()));
                let mut world = Some(World(Arc::clone(&shared)));
                let error = runtime.start(&mut world, 1, "count.ai").unwrap_err();
                assert!(error.contains(name), "{error}");
                assert!(shared.lock().unwrap().gold.is_empty());
                assert!(shared.lock().unwrap().active.is_empty());
            }
        }
    }

    #[test]
    fn debug_text_dispatch_requires_source_admission_and_has_no_observable_writes() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for (name, values) in [
            ("DisplayText", 0),
            ("DisplayTextI", 1),
            ("DisplayTextII", 2),
            ("DisplayTextIII", 3),
        ] {
            let mut args = vec![
                Value::Int(i32::MIN),
                Value::Str("%s %n %d unformatted\n".into()),
            ];
            args.extend((0..values).map(|_| Value::Int(i32::MAX)));
            shared.lock().unwrap().silent_debug = false;
            assert!(
                host.native(name, &args)
                    .unwrap_err()
                    .contains("not admitted")
            );
            shared.lock().unwrap().silent_debug = true;
            assert_eq!(host.native(name, &args).unwrap(), Value::Null);
            args[1] = Value::Null;
            assert_eq!(host.native(name, &args).unwrap(), Value::Null);
            let mut bad = args.clone();
            bad[0] = Value::Bool(false);
            assert!(host.native(name, &bad).is_err());
            bad = args.clone();
            bad[1] = Value::Int(17);
            assert!(host.native(name, &bad).is_err());
            if values > 0 {
                bad = args.clone();
                bad[2] = Value::Real(1.);
                assert!(host.native(name, &bad).is_err());
            }
            args.pop();
            assert!(host.native(name, &args).is_err());
            assert!(host.native(name, &[]).is_err());
        }
        let state = shared.lock().unwrap();
        assert!(state.gold.is_empty());
        assert!(state.active.is_empty());
        assert_eq!(state.clock, 0.);
    }

    #[test]
    fn debug_text_declarations_refuse_before_globals_or_world_activation() {
        for (name, params) in [
            ("DisplayText", "integer p, string text"),
            ("DisplayTextI", "integer p, string text, integer v"),
            (
                "DisplayTextII",
                "integer p, string text, integer a, integer b",
            ),
            (
                "DisplayTextIII",
                "integer p, string text, integer a, integer b, integer c",
            ),
        ] {
            let declaration = format!("native {name} takes {params} returns nothing\n");
            for (common, ai_common) in [
                (
                    COMMON.to_owned(),
                    format!(
                        "{AI_COMMON}{}",
                        declaration.replace("returns nothing", "returns integer")
                    ),
                ),
                (
                    COMMON.to_owned(),
                    format!("{AI_COMMON}constant {declaration}"),
                ),
                (
                    COMMON.to_owned(),
                    format!("{AI_COMMON}native {name} takes nothing returns nothing\n"),
                ),
                (format!("{COMMON}{declaration}"), AI_COMMON.to_owned()),
                (
                    format!("{COMMON}{declaration}"),
                    format!("{AI_COMMON}{declaration}"),
                ),
            ] {
                let script = program_with_sources(
                    "synthetic:debug.ai",
                    "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                    &common,
                    &ai_common,
                );
                let mut runtime = Runtime::<World>::default();
                runtime.set_loader(move |_| Ok(Arc::clone(&script)));
                let shared = Arc::new(Mutex::new(State::default()));
                let mut world = Some(World(Arc::clone(&shared)));
                let error = runtime.start(&mut world, 1, "debug.ai").unwrap_err();
                assert!(error.contains(name), "{error}");
                assert!(shared.lock().unwrap().gold.is_empty());
                assert!(shared.lock().unwrap().active.is_empty());
            }
        }
    }

    #[test]
    fn food_queries_require_common_source_constant_integer_contracts() {
        for name in ["GetFoodMade", "GetFoodUsed"] {
            let good = format!("constant native {name} takes integer id returns integer\n");
            for (common, ai_common) in [
                (
                    format!(
                        "{COMMON}{}",
                        good.replace("returns integer", "returns real")
                    ),
                    AI_COMMON.to_owned(),
                ),
                (
                    format!("{COMMON}{}", good.replace("constant native", "native")),
                    AI_COMMON.to_owned(),
                ),
                (
                    format!(
                        "{COMMON}{}",
                        good.replace("takes integer id", "takes nothing")
                    ),
                    AI_COMMON.to_owned(),
                ),
                (COMMON.to_owned(), format!("{AI_COMMON}{good}")),
                (format!("{COMMON}{good}"), format!("{AI_COMMON}{good}")),
            ] {
                let script = program_with_sources(
                    "synthetic:food.ai",
                    "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                    &common,
                    &ai_common,
                );
                let mut runtime = Runtime::<World>::default();
                runtime.set_loader(move |_| Ok(Arc::clone(&script)));
                let shared = Arc::new(Mutex::new(State::default()));
                let mut world = Some(World(Arc::clone(&shared)));
                let error = runtime.start(&mut world, 1, "food.ai").unwrap_err();
                assert!(error.contains(name), "{error}");
                assert!(shared.lock().unwrap().gold.is_empty());
                assert!(shared.lock().unwrap().active.is_empty());
            }
        }
    }

    #[test]
    fn replacement_abi_and_runtime_arguments_refuse_without_writes() {
        for declaration in [
            "native SetReplacementCount takes boolean count returns nothing\n",
            "native SetReplacementCount takes integer count returns integer\n",
            "constant native SetReplacementCount takes integer count returns nothing\n",
            "native SetReplacementCount takes nothing returns nothing\n",
        ] {
            let script = program_with_ai_common(
                "synthetic:replacements.ai",
                "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()),null,17)\nendfunction\n",
                &format!("{AI_COMMON}{declaration}"),
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "replacements.ai").unwrap_err();
            assert!(error.contains("SetReplacementCount"), "{error}");
            assert!(shared.lock().unwrap().gold.is_empty());
            assert!(shared.lock().unwrap().active.is_empty());
        }
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        assert!(
            host.native("SetReplacementCount", &[Value::Int(17)])
                .is_err()
        );
        shared.lock().unwrap().active.insert(1, false);
        for args in [
            vec![],
            vec![Value::Bool(true)],
            vec![Value::Real(1.0)],
            vec![Value::Int(1), Value::Int(2)],
        ] {
            assert!(host.native("SetReplacementCount", &args).is_err());
            assert!(shared.lock().unwrap().replacement_counts.is_empty());
        }
        assert_eq!(
            host.native("SetReplacementCount", &[Value::Int(i32::MIN)])
                .unwrap(),
            Value::Null
        );
        assert_eq!(
            shared.lock().unwrap().replacement_counts,
            [(1, i32::MIN)].into()
        );
        let failing = program_with_ai_common(
            "synthetic:replacement-failure.ai",
            "function main takes nothing returns nothing\ncall SetReplacementCount(73)\ncall Unsupported()\nendfunction\n",
            &format!(
                "{AI_COMMON}native SetReplacementCount takes integer count returns nothing\nnative Unsupported takes nothing returns nothing\n"
            ),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&failing)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(
            runtime
                .start(&mut world, 2, "replacement-failure.ai")
                .is_err()
        );
        assert_eq!(
            shared.lock().unwrap().replacement_counts,
            [(1, i32::MIN)].into()
        );
        assert!(!shared.lock().unwrap().active.contains_key(&2));
        assert!(world.is_some());
    }

    #[test]
    fn malformed_new_heroes_declarations_refuse_before_activation_or_main_writes() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\ncall SetNewHeroes(true)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_NEW_HEROES.replace("boolean flag", "integer flag")
                ),
            ),
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_NEW_HEROES.replace("returns nothing", "returns integer")
                ),
            ),
            (
                COMMON.into(),
                format!("{AI_COMMON}constant {AI_NEW_HEROES}"),
            ),
            (format!("{COMMON}{AI_NEW_HEROES}"), AI_COMMON.into()),
        ] {
            let script = program_with_sources("synthetic:new-heroes.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "new-heroes.ai").unwrap_err();
            assert!(error.contains("SetNewHeroes"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.new_heroes.is_empty());
            assert!(state.gold.is_empty());
            assert!(world.is_some());
        }
    }

    #[test]
    fn new_heroes_dispatch_refuses_bad_arguments_and_failed_main_retires_the_flag() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            let error = host.native("SetNewHeroes", &args).unwrap_err();
            assert!(error.contains("SetNewHeroes"), "{error}");
            assert!(shared.lock().unwrap().new_heroes.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:new-heroes.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\ncall SetNewHeroes(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_TARGET}{AI_NEW_HEROES}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(runtime.start(&mut world, 1, "new-heroes.ai").is_err());
        let state = shared.lock().unwrap();
        assert!(state.active.is_empty());
        assert!(state.target_heroes.is_empty());
        assert!(state.new_heroes.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn slow_chopping_flags_use_each_ai_player_and_wake_without_changing_other_flags() {
        let ai_common = format!("{AI_COMMON}{AI_TARGET}{AI_SLOW_CHOPPING}");
        let script = program_with_ai_common(
            "synthetic:slow-chopping.ai",
            "function main takes nothing returns nothing\ncall SetSlowChopping(GetAiPlayer() == 2)\ncall SetTargetHeroes(GetAiPlayer() == 1)\ncall Sleep(0.25)\ncall SetSlowChopping(GetAiPlayer() != 2)\nendfunction\n",
            &ai_common,
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        for player in [1, 2] {
            runtime
                .start(&mut world, player, "slow-chopping.ai")
                .unwrap();
        }
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.slow_chopping, [(1, false), (2, true)].into());
            assert_eq!(state.target_heroes, [(1, true), (2, false)].into());
            assert!(state.units_flee.is_empty());
        }
        shared.lock().unwrap().clock = 0.25;
        while let Some((_, player, ticket)) = runtime.next_wake(0.25) {
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        let state = shared.lock().unwrap();
        assert_eq!(state.slow_chopping, [(1, true), (2, false)].into());
        assert_eq!(state.target_heroes, [(1, true), (2, false)].into());
        assert!(state.units_flee.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn malformed_slow_chopping_declarations_refuse_before_activation_or_main_writes() {
        let body = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 17)\ncall SetSlowChopping(true)\nendfunction\n";
        for (common, ai_common) in [
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_SLOW_CHOPPING.replace("boolean flag", "integer flag")
                ),
            ),
            (
                COMMON.into(),
                format!(
                    "{AI_COMMON}{}",
                    AI_SLOW_CHOPPING.replace("returns nothing", "returns integer")
                ),
            ),
            (
                COMMON.into(),
                format!("{AI_COMMON}constant {AI_SLOW_CHOPPING}"),
            ),
            (format!("{COMMON}{AI_SLOW_CHOPPING}"), AI_COMMON.into()),
        ] {
            let script =
                program_with_sources("synthetic:slow-chopping.ai", body, &common, &ai_common);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime
                .start(&mut world, 1, "slow-chopping.ai")
                .unwrap_err();
            assert!(error.contains("SetSlowChopping"), "{error}");
            let state = shared.lock().unwrap();
            assert!(state.active.is_empty());
            assert!(state.slow_chopping.is_empty());
            assert!(state.gold.is_empty());
            assert!(world.is_some());
        }
    }

    #[test]
    fn slow_chopping_dispatch_refuses_bad_arguments_and_failed_main_retires_the_flag() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for args in [
            vec![],
            vec![Value::Int(1)],
            vec![Value::Null],
            vec![Value::Bool(true), Value::Bool(false)],
        ] {
            let error = host.native("SetSlowChopping", &args).unwrap_err();
            assert!(error.contains("SetSlowChopping"), "{error}");
            assert!(shared.lock().unwrap().slow_chopping.is_empty());
        }
        let script = program_with_ai_common(
            "synthetic:slow-chopping.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\ncall SetSlowChopping(true)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &format!("{AI_COMMON}{AI_TARGET}{AI_SLOW_CHOPPING}"),
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(runtime.start(&mut world, 1, "slow-chopping.ai").is_err());
        let state = shared.lock().unwrap();
        assert!(state.active.is_empty());
        assert!(state.target_heroes.is_empty());
        assert!(state.slow_chopping.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn failed_wake_retires_only_its_discarded_vm_and_shared_flags() {
        let common = format!("{AI_COMMON}{AI_TARGET}{AI_FLEE}{AI_GROUP_FLEE}{AI_SLOW_CHOPPING}");
        let failed = program_with_ai_common(
            "synthetic:failed.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\ncall SetUnitsFlee(true)\ncall SetGroupsFlee(true)\ncall SetSlowChopping(true)\ncall Sleep(0.25)\ncall GetUnitGoldCost(0)\nendfunction\n",
            &common,
        );
        let peer = program_with_ai_common(
            "synthetic:peer.ai",
            "function main takes nothing returns nothing\ncall SetTargetHeroes(false)\ncall SetUnitsFlee(false)\ncall SetGroupsFlee(false)\ncall SetSlowChopping(false)\ncall Sleep(1.0)\nendfunction\n",
            &common,
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |name| match name {
            "failed.ai" => Ok(Arc::clone(&failed)),
            "peer.ai" => Ok(Arc::clone(&peer)),
            _ => Err("missing synthetic program".into()),
        });
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "failed.ai").unwrap();
        runtime.start(&mut world, 2, "peer.ai").unwrap();
        let loads = runtime.remaining_loads;
        shared.lock().unwrap().clock = 0.25;
        let (_, player, ticket) = runtime.next_wake(0.25).unwrap();
        assert_eq!(player, 1);
        let error = runtime.resume(&mut world, player, ticket).unwrap_err();
        assert!(error.contains("GetUnitGoldCost"), "{error}");
        assert!(!runtime.active.contains_key(&1));
        assert!(runtime.active.contains_key(&2));
        assert_eq!(runtime.remaining_loads, loads);
        assert!(world.is_some());
        assert!(world.as_mut().unwrap().ai_set_units_flee(1, true).is_err());
        assert!(world.as_mut().unwrap().ai_set_groups_flee(1, true).is_err());
        assert!(
            world
                .as_mut()
                .unwrap()
                .ai_set_slow_chopping(1, true)
                .is_err()
        );
        let state = shared.lock().unwrap();
        assert_eq!(state.active.keys().copied().collect::<Vec<_>>(), [2]);
        assert_eq!(state.target_heroes, [(2, false)].into());
        assert_eq!(state.units_flee, [(2, false)].into());
        assert_eq!(state.groups_flee, [(2, false)].into());
        assert_eq!(state.slow_chopping, [(2, false)].into());
        drop(state);
        assert_eq!(runtime.next_wake(1.0).unwrap().1, 2);
    }

    #[test]
    fn set_target_heroes_requires_the_admitted_ai_common_declaration_and_active_player() {
        let ai_common = format!("{AI_COMMON}{AI_TARGET}");
        let body = "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\nendfunction\n";
        let script = program_with_ai_common("synthetic:red.ai", body, &ai_common);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "red.ai").unwrap();
        {
            let state = shared.lock().unwrap();
            assert_eq!(state.active.get(&1), Some(&false));
            assert_eq!(state.target_heroes.get(&1), Some(&true));
        }
        assert!(world.is_some());
    }

    #[test]
    fn failed_ai_main_rolls_back_the_activation_and_target_flag() {
        let ai_common = format!("{AI_COMMON}{AI_TARGET}");
        let body = "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\ncall GetUnitGoldCost(0)\nendfunction\n";
        let script = program_with_ai_common("synthetic:red.ai", body, &ai_common);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "red.ai").unwrap_err();
        assert!(error.contains("GetUnitGoldCost"), "{error}");
        let state = shared.lock().unwrap();
        assert!(state.active.is_empty());
        assert!(state.target_heroes.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn malformed_set_target_heroes_declaration_refuses_before_main_runs() {
        let ai_common = format!(
            "{AI_COMMON}{}",
            AI_TARGET.replace("boolean flag", "integer flag")
        );
        let body = "function main takes nothing returns nothing\ncall SetTargetHeroes(true)\nendfunction\n";
        let script = program_with_ai_common("synthetic:red.ai", body, &ai_common);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "red.ai").unwrap_err();
        assert!(error.contains("SetTargetHeroes"), "{error}");
        assert!(error.contains("declaration"), "{error}");
        assert!(shared.lock().unwrap().active.is_empty());
        assert!(world.is_some());
    }

    #[test]
    fn malformed_ai_native_abi_refuses_before_globals_or_spawned_child_write() {
        let body = "globals\ninteger g = 0\nendglobals\nfunction child takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 11)\nendfunction\nfunction main takes nothing returns nothing\ncall StartThread(function child)\nendfunction\n";
        for declaration in [
            AI_COMMON.replace(
                "StartThread takes code callback returns nothing",
                "StartThread takes code callback returns integer",
            ),
            AI_COMMON.replace("native Sleep", "constant native Sleep"),
            AI_COMMON.replace(
                "GetAiPlayer takes nothing returns integer",
                "GetAiPlayer takes nothing returns real",
            ),
            AI_COMMON.replace(
                "GetUpgradeLevel takes integer id returns integer",
                "GetUpgradeLevel takes integer id returns real",
            ),
            AI_COMMON.replace(
                "GetUnitGoldCost takes integer unitid returns integer",
                "GetUnitGoldCost takes integer unitid returns real",
            ),
            AI_COMMON.replace(
                "GetUnitWoodCost takes integer unitid returns integer",
                "GetUnitWoodCost takes real unitid returns integer",
            ),
        ] {
            let script = program_with_ai_common("synthetic:red.ai", body, &declaration);
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&script)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(Arc::clone(&shared)));
            let error = runtime.start(&mut world, 1, "red.ai").unwrap_err();
            assert!(error.contains("declaration"), "{error}");
            assert!(world.is_some());
            assert!(shared.lock().unwrap().gold.is_empty());
        }
        let common = format!("{COMMON}{AI_COMMON}");
        let script =
            program_with_sources("synthetic:red.ai", body, &common, "// empty AI common\n");
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "red.ai").unwrap_err();
        assert!(error.contains("declaration"), "{error}");
        assert!(world.is_some());
        assert!(shared.lock().unwrap().gold.is_empty());

        let moved = format!("{COMMON}native GetUpgradeLevel takes integer id returns integer\n");
        let ai_common = AI_COMMON.replace(
            "native GetUpgradeLevel takes integer id returns integer\n",
            "",
        );
        let script = program_with_sources("synthetic:red.ai", body, &moved, &ai_common);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        let error = runtime.start(&mut world, 1, "red.ai").unwrap_err();
        assert!(error.contains("GetUpgradeLevel"), "{error}");
        assert!(world.is_some());
        assert!(shared.lock().unwrap().gold.is_empty());
    }

    #[test]
    fn ai_queries_reject_wrong_arity_and_type_without_touching_world() {
        let shared = Arc::new(Mutex::new(State::default()));
        let mut host = AiHost::new(1, World(Arc::clone(&shared)));
        for name in [
            "GetUpgradeLevel",
            "GetUnitGoldCost",
            "GetUnitWoodCost",
            "GetUnitBuildTime",
            "GetFoodMade",
            "GetFoodUsed",
        ] {
            for args in [
                vec![],
                vec![Value::Real(5.0)],
                vec![Value::Int(5), Value::Int(6)],
            ] {
                assert!(host.native(name, &args).unwrap_err().contains("integer"));
                assert!(host.world.is_some());
                assert!(shared.lock().unwrap().gold.is_empty());
            }
        }
    }

    struct Source {
        info: SourceInfo,
        exact: Option<Result<&'static [u8], ()>>,
    }

    impl ContentSource for Source {
        fn info(&self) -> &SourceInfo {
            &self.info
        }
        fn paths(&self) -> Result<Vec<String>, SourceError> {
            let mut paths = vec!["Alt\\unit.ai".into()];
            if self.exact.is_some() {
                paths.push("unit.ai".into());
            }
            Ok(paths)
        }
        fn read(&self, member: &str) -> Result<Option<SourceContent>, SourceError> {
            let bytes = match member {
                "Alt\\unit.ai" => b"fallback".as_slice(),
                "unit.ai" => self
                    .exact
                    .as_ref()
                    .ok_or(SourceError::InvalidInput {
                        detail: "absent".into(),
                    })?
                    .as_ref()
                    .map_err(|()| SourceError::InvalidInput {
                        detail: "unreadable".into(),
                    })?,
                _ => return Ok(None),
            };
            Ok(Some(SourceContent {
                bytes: bytes.to_vec(),
                declared_length: bytes.len() as u64,
                locator: member.into(),
            }))
        }
        fn read_bounded(
            &self,
            member: &str,
            limit: u64,
        ) -> Result<Option<SourceContent>, SourceError> {
            let content = self.read(member)?;
            if content
                .as_ref()
                .is_some_and(|content| content.declared_length > limit)
            {
                return Err(SourceError::Limit {
                    requested: content.unwrap().declared_length,
                    limit,
                });
            }
            Ok(content)
        }
    }

    #[test]
    fn image_named_exact_source_wins_and_only_absence_uses_prefix() {
        let names = SourceNames::from_addresses(
            |at| {
                Ok(match at {
                    1 => "root.j",
                    2 => "other.ai",
                    3 => "Alt\\",
                    _ => panic!("unexpected address"),
                }
                .into())
            },
            [1, 2, 3],
        )
        .unwrap();
        assert_eq!(names.common, "root.j");
        for (exact, expected) in [
            (Some(Ok(b"exact".as_slice())), Some(b"exact".as_slice())),
            (None, Some(b"fallback".as_slice())),
            (Some(Err(())), None),
        ] {
            let reader = pcx_assets::Resolver::new(
                GameMode::default(),
                None,
                vec![ArchiveLayer {
                    priority: 1,
                    source: Box::new(Source {
                        info: SourceInfo {
                            id: "synthetic".into(),
                            kind: LayerKind::Mpq,
                            origin: "synthetic.mpq".into(),
                            version: Some("fixture".into()),
                        },
                        exact,
                    }),
                }],
            )
            .unwrap();
            let result = names.resolve(&reader, "unit.ai");
            match expected {
                Some(bytes) => assert_eq!(result.unwrap().bytes, bytes),
                None => assert!(result.unwrap_err().to_string().contains("unreadable")),
            }
        }
    }

    #[test]
    fn nested_pause_polls_retained_tickets_and_preserves_other_players_wakes() {
        let script = program(
            "synthetic:pause.ai",
            "globals\ninteger count=0\nendglobals\nfunction main takes nothing returns nothing\ncall Sleep(1.0)\nset count=count+1\ncall Sleep(1.0)\nset count=count+1\nendfunction\n",
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        runtime.set_pause_rules(Ok(crate::campaign_ai_pause_policy::Rules {
            initial: 0,
            retry_seconds: 1.0,
            retry_word: 1.0f32.to_bits(),
        }));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "pause.ai").unwrap();
        runtime.start(&mut world, 2, "pause.ai").unwrap();
        runtime.pause(1, true).unwrap();
        runtime.pause(1, true).unwrap();
        while let Some((deadline, player, ticket)) = runtime.next_wake(2.0) {
            shared.lock().unwrap().clock = deadline;
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(runtime.active[&1].global("count"), Value::Int(0));
        assert_eq!(runtime.active[&2].global("count"), Value::Int(2));
        runtime.pause(1, false).unwrap();
        shared.lock().unwrap().clock = 3.0;
        let (deadline, player, ticket) = runtime.next_wake(3.0).unwrap();
        assert_eq!((deadline, player), (3.0, 1));
        runtime.resume(&mut world, player, ticket).unwrap();
        assert_eq!(runtime.active[&1].global("count"), Value::Int(0));
        runtime.pause(1, false).unwrap();
        assert_eq!(runtime.next_wake(3.5), None);
        let (deadline, player, ticket) = runtime.next_wake(4.0).unwrap();
        assert_eq!((deadline, player), (4.0, 1));
        shared.lock().unwrap().clock = 4.0;
        runtime.resume(&mut world, player, ticket).unwrap();
        assert_eq!(runtime.active[&1].global("count"), Value::Int(1));
        shared.lock().unwrap().clock = 5.0;
        let (_, player, ticket) = runtime.next_wake(5.0).unwrap();
        runtime.resume(&mut world, player, ticket).unwrap();
        assert_eq!(runtime.active[&1].global("count"), Value::Int(2));
        assert!(world.is_some());
        assert_eq!(runtime.next_wake(10.0), None);
    }

    #[test]
    fn paused_continuation_fault_restores_world_and_retires_its_pause_state() {
        let script = program(
            "synthetic:pause.ai",
            "function main takes nothing returns nothing\ncall Sleep(1.0)\ncall SetPlayerState(Player(GetAiPlayer()),null,7)\nendfunction\n",
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        runtime.set_pause_rules(Ok(crate::campaign_ai_pause_policy::Rules {
            initial: 0,
            retry_seconds: 1.0,
            retry_word: 1.0f32.to_bits(),
        }));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "pause.ai").unwrap();
        runtime.pause(1, true).unwrap();
        let ticket = *runtime
            .active
            .get_mut(&1)
            .unwrap()
            .host()
            .sleepers
            .keys()
            .next()
            .unwrap();
        shared.lock().unwrap().clock = 1.0;
        runtime.resume(&mut world, 1, ticket).unwrap();
        assert_eq!(
            runtime.active.get_mut(&1).unwrap().host().sleepers[&ticket].legacy_deadline,
            Some(2.0)
        );
        assert!(shared.lock().unwrap().gold.is_empty());
        shared.lock().unwrap().clock = 2.0;
        runtime.pause(1, false).unwrap();
        shared.lock().unwrap().callbacks = true;
        assert!(
            runtime
                .resume(&mut world, 1, ticket)
                .unwrap_err()
                .contains("map callbacks")
        );
        assert!(world.is_some());
        assert!(!runtime.active.contains_key(&1));
        assert!(shared.lock().unwrap().gold.is_empty());
        shared.lock().unwrap().callbacks = false;
        runtime.start(&mut world, 1, "pause.ai").unwrap();
        assert!(
            runtime
                .active
                .get_mut(&1)
                .unwrap()
                .host()
                .pause_depth
                .is_none()
        );
        assert_eq!(runtime.next_wake(3.0).unwrap().0, 3.0);
    }

    #[test]
    fn unadmitted_pause_refuses_active_context_without_consuming_sleep_or_world() {
        let script = program(
            "synthetic:pause.ai",
            "function main takes nothing returns nothing\ncall Sleep(1.0)\nendfunction\n",
        );
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.pause(1, true).unwrap();
        runtime.start(&mut world, 1, "pause.ai").unwrap();
        assert!(runtime.pause(1, true).unwrap_err().contains("not admitted"));
        assert_eq!(runtime.next_wake(1.0).unwrap().0, 1.0);
        assert!(world.is_some());
    }

    #[test]
    fn two_ai_programs_keep_globals_and_sleepers_separate_on_one_world() {
        let source = "globals\ninteger localCount = 0\nendglobals\nfunction child takes nothing returns nothing\ncall Sleep(1.0)\nset localCount = localCount + 10\ncall SetPlayerState(Player(GetAiPlayer()), null, GetPlayerState(Player(GetAiPlayer()), null) + 1)\nendfunction\nfunction main takes nothing returns nothing\nset localCount = 1\ncall StartThread(function child)\ncall Sleep(2.0)\nset localCount = localCount + 100\nendfunction\n";
        let red = program("synthetic:red.ai", source);
        let purple = program("synthetic:purple.ai", source);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |name| match name {
            "red.ai" => Ok(Arc::clone(&red)),
            "purple.ai" => Ok(Arc::clone(&purple)),
            _ => Err("missing synthetic AI".into()),
        });
        let shared = Arc::new(Mutex::new(State::default()));
        let mut world = Some(World(Arc::clone(&shared)));
        runtime.start(&mut world, 1, "red.ai").unwrap();
        assert_eq!(runtime.active[&1].global("localCount"), Value::Int(1));
        runtime.start(&mut world, 2, "purple.ai").unwrap();
        let remaining = runtime.remaining_loads;
        runtime.start(&mut world, 1, "purple.ai").unwrap();
        assert_eq!(runtime.remaining_loads, remaining);
        assert!(runtime.start(&mut world, 3, "missing.ai").is_err());
        assert_eq!(runtime.active.len(), 2);
        assert!(world.is_some());
        assert_eq!(runtime.active[&1].global("localCount"), Value::Int(1));
        assert_eq!(runtime.active[&2].global("localCount"), Value::Int(1));
        assert_eq!(runtime.next_wake(0.5), None);
        shared.lock().unwrap().clock = 1.0;
        for _ in 0..2 {
            let (_, player, ticket) = runtime.next_wake(1.0).unwrap();
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(shared.lock().unwrap().gold.len(), 2);
        assert_eq!(runtime.active[&1].global("localCount"), Value::Int(11));
        assert_eq!(runtime.active[&2].global("localCount"), Value::Int(11));
        shared.lock().unwrap().clock = 2.0;
        for _ in 0..2 {
            let (_, player, ticket) = runtime.next_wake(2.0).unwrap();
            runtime.resume(&mut world, player, ticket).unwrap();
        }
        assert_eq!(runtime.active[&1].global("localCount"), Value::Int(111));
        assert_eq!(runtime.active[&2].global("localCount"), Value::Int(111));
        let remaining = runtime.remaining_loads;
        runtime.start(&mut world, 1, "purple.ai").unwrap();
        assert_eq!(runtime.remaining_loads, remaining);
        assert_eq!(runtime.active[&1].global("localCount"), Value::Int(111));
    }

    #[test]
    fn map_callback_risk_refuses_ai_write_before_world_mutation() {
        let source = "function main takes nothing returns nothing\ncall SetPlayerState(Player(GetAiPlayer()), null, 7)\nendfunction\n";
        let script = program("synthetic:red.ai", source);
        let mut runtime = Runtime::<World>::default();
        runtime.set_loader(move |_| Ok(Arc::clone(&script)));
        let shared = Arc::new(Mutex::new(State {
            callbacks: true,
            ..State::default()
        }));
        let mut world = Some(World(Arc::clone(&shared)));
        assert!(
            runtime
                .start(&mut world, 1, "red.ai")
                .unwrap_err()
                .contains("map callbacks")
        );
        assert!(world.is_some());
        assert!(shared.lock().unwrap().gold.is_empty());
    }

    #[test]
    #[ignore = "requires the locally supplied selected campaign script sources"]
    fn selected_human02_ai_sources_execute_to_named_frontiers() {
        let read = |key: &str| std::fs::read(std::env::var(key).unwrap()).unwrap();
        let names = SourceNames::selected(&read("PCX_CAMPAIGN_IMAGE")).unwrap();
        assert!(!names.common.is_empty() && !names.ai_common.is_empty());
        let common = read("PCX_CAMPAIGN_AI_COMMON_J");
        let ai_common = read("PCX_CAMPAIGN_AI_COMMON_AI");
        let red = read("PCX_CAMPAIGN_AI_RED");
        let purple = read("PCX_CAMPAIGN_AI_PURPLE");
        for (name, bytes) in [("red.ai", red), ("purple.ai", purple)] {
            let scripts = Arc::new(
                MapScripts::compile(
                    AssetIdentity {
                        edition: "selected-local".into(),
                        version: "selected-client".into(),
                        source: name.into(),
                    },
                    ScriptAsset {
                        label: "selected:common.j",
                        bytes: &common,
                    },
                    ScriptAsset {
                        label: "selected:common.ai",
                        bytes: &ai_common,
                    },
                    ScriptAsset {
                        label: name,
                        bytes: &bytes,
                    },
                    None,
                )
                .unwrap(),
            );
            let mut runtime = Runtime::<World>::default();
            runtime.set_loader(move |_| Ok(Arc::clone(&scripts)));
            let shared = Arc::new(Mutex::new(State::default()));
            let mut world = Some(World(shared));
            let error = runtime.start(&mut world, 1, name).unwrap_err();
            assert!(world.is_some());
            assert!(
                error.contains("no source-qualified world behavior"),
                "{name}: {error}"
            );
            let frontier = if name == "red.ai" {
                "SetTargetHeroes"
            } else {
                "SetHeroLevels"
            };
            assert!(error.contains(frontier), "{name}: {error}");
            eprintln!("{name}: {error}");
        }
    }
}

#[cfg(test)]
mod native_string_forwarding_tests {
    use super::*;
    #[test]
    fn string_rules_ai_forwards_raw_bytes_and_refuses_unlent_world() {
        let world = crate::neutral_player::native_case_world_fixture(
            None,
            crate::playercolor_host::ScriptStringPolicy::synthetic_fixture(),
        );
        let program = world.context().scripts.shared_program();
        let mut ai = AiHost::new(1, world);
        let world = ai.world.take().unwrap();
        assert!(
            ai.string_case(b"jm", true)
                .unwrap_err()
                .contains("world is not lent")
        );
        assert!(
            ai.substring(b"x", 0, 1)
                .unwrap_err()
                .contains("world is not lent")
        );
        ai.world = Some(world);
        let mut vm = pcx_script::Vm::new(&program, ai);
        assert_eq!(
            vm.call("change", &[Value::Str("jm".into())]).unwrap(),
            Value::Str("eh".into())
        );
        assert_eq!(
            vm.call("cut", &[Value::Str(vec![0xff].into())]).unwrap(),
            Value::Str(vec![0xff].into())
        );
    }
    #[test]
    fn string_hash_ai_forwards_raw_to_lent_world_and_refuses_unlent_world() {
        let policy = crate::playercolor_host::ScriptHashPolicy::synthetic_fixture();
        let expected = policy.hash(b"TRIGSTR_7").unwrap();
        let world = crate::neutral_player::native_hash_world_fixture(None, Some(policy));
        let program = world.context().scripts.shared_program();
        let mut ai = AiHost::new(1, world);
        let world = ai.world.take().unwrap();
        assert!(
            ai.string_hash(b"raw")
                .unwrap_err()
                .contains("world is not lent")
        );
        ai.world = Some(world);
        let mut vm = pcx_script::Vm::new(&program, ai);
        assert_eq!(
            vm.call("hash", &[Value::Str("TRIGSTR_7".into())]).unwrap(),
            Value::Int(expected)
        );
    }
    #[test]
    fn native_string_ai_world_is_selected_and_unlent_world_has_no_fallback() {
        let world = crate::neutral_player::native_string_world_fixture(Some(
            b"STRING 7\r\n{\r\nTRIGSTR_23\r\n}\r\n",
        ));
        let program = world.context().scripts.shared_program();
        let mut ai = AiHost::new(1, world);
        assert_eq!(ai.native_table_string(91).unwrap(), None);
        let world = ai.world.take().unwrap();
        assert!(
            ai.native_table_string(7)
                .unwrap_err()
                .contains("world is not lent")
        );
        ai.world = Some(world);
        let mut vm = pcx_script::Vm::new(&program, ai);
        assert_eq!(vm.call("length", &[]).unwrap(), Value::Int(10));
    }
}
