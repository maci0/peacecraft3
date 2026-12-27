//! Executed `EndGame` and `ChangeLevel` requests. The host records each request and
//! returns to the calling VM, which keeps running; the consumer decides when the
//! session ends. This scheduling choice does not claim unobserved native
//! `ChangeLevel` teardown. Score-screen presentation is not implemented: the
//! request carries the flag only. `ForceCampaignSelectScreen` sets a flag that no
//! consumer reads yet: the return to the selection screen is not implemented.
use super::{Error, Failure, ObjectHost};
use crate::{campaign_progress::Progress, game_cache::Storage};
use pcx_script::Value;
use std::sync::Arc;

const END_GAME: &str = "EndGame";
const MISSION: &str = "SetMissionAvailable";
const CAMPAIGN: &str = "SetCampaignAvailable";
const NEXT_LEVEL: &str = "SetNextLevel";
const CHANGE_LEVEL: &str = "ChangeLevel";
const CAMPAIGN_SELECT: &str = "ForceCampaignSelectScreen";
const DO_NOT_SAVE_REPLAY: &str = "DoNotSaveReplay";
const TUTORIAL_CLEARED: &str = "SetTutorialCleared";
const OP_CINEMATIC: &str = "SetOpCinematicAvailable";
const ED_CINEMATIC: &str = "SetEdCinematicAvailable";
const SAVE_GAME_EXISTS: &str = "SaveGameExists";
const SAVE_GAME: &str = "SaveGame";
const LOAD_GAME: &str = "LoadGame";
const COPY_SAVE_GAME: &str = "CopySaveGame";
const REMOVE_SAVE_DIR: &str = "RemoveSaveDirectory";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameExitRequest {
    /// The script's `doScoreScreen` argument.
    pub score_screen: bool,
    /// `ChangeLevel`'s verbatim target, or `None` when this request came from `EndGame`.
    pub next_level: Option<String>,
}

pub(super) struct GameExits {
    admitted: [bool; 15],
    max_pending: usize,
    requests: Vec<GameExitRequest>,
    progress: Option<(Progress, Arc<dyn Storage>)>,
    next_level: Option<String>,
    campaign_select_requested: bool,
}

impl ObjectHost {
    /// Validates declared exit, mission-availability, next-map and change-level natives
    /// against the selected source. Missing declarations stay unsupported; progress
    /// storage is attached separately.
    pub fn with_game_exit(mut self, max_pending: usize) -> Result<Self, Error> {
        if self.game_exit.is_some() {
            return Err(self
                .inner
                .error(END_GAME, Failure::ClockState("game exit already admitted")));
        }
        std::alloc::Layout::array::<GameExitRequest>(max_pending)
            .map_err(|_| self.inner.error(END_GAME, Failure::Capacity))?;
        let mut admitted = [false; 15];
        for (index, (name, args, result, is_constant)) in [
            (END_GAME, &["boolean"][..], "nothing", false),
            (
                MISSION,
                &["integer", "integer", "boolean"][..],
                "nothing",
                false,
            ),
            (NEXT_LEVEL, &["string"][..], "nothing", false),
            (CHANGE_LEVEL, &["string", "boolean"][..], "nothing", false),
            (CAMPAIGN, &["integer", "boolean"][..], "nothing", false),
            (CAMPAIGN_SELECT, &[][..], "nothing", false),
            (DO_NOT_SAVE_REPLAY, &[][..], "nothing", false),
            (TUTORIAL_CLEARED, &["boolean"][..], "nothing", false),
            (OP_CINEMATIC, &["integer", "boolean"][..], "nothing", false),
            (ED_CINEMATIC, &["integer", "boolean"][..], "nothing", false),
            (SAVE_GAME_EXISTS, &["string"][..], "boolean", false),
            (SAVE_GAME, &["string"][..], "nothing", false),
            (LOAD_GAME, &["string", "boolean"][..], "nothing", false),
            (COPY_SAVE_GAME, &["string", "string"][..], "boolean", false),
            (REMOVE_SAVE_DIR, &["string"][..], "boolean", false),
        ]
        .into_iter()
        .enumerate()
        {
            if self.inner.program.natives().get(name).is_none()
                && self.inner.program.natives().ambiguous(name).is_none()
            {
                continue;
            }
            Self::contract_in(&self.inner, name, args, result, is_constant, None, false)?;
            let source = &self
                .inner
                .program
                .natives()
                .get(name)
                .expect("checked native")
                .source;
            if self
                .inner
                .program
                .natives()
                .get("CreateTimer")
                .is_none_or(|n| &n.source != source)
            {
                return Err(self.inner.error(name, Failure::Source));
            }
            admitted[index] = true;
        }
        if !admitted.iter().any(|value| *value) {
            return Ok(self);
        }
        self.game_exit = Some(GameExits {
            admitted,
            max_pending,
            requests: Vec::new(),
            progress: None,
            next_level: None,
            campaign_select_requested: false,
        });
        Ok(self)
    }

    pub fn game_exit_admitted(&self) -> bool {
        self.game_exit
            .as_ref()
            .is_some_and(|state| state.admitted[0])
    }

    /// Whether an executed `ForceCampaignSelectScreen` has been recorded. No consumer
    /// acts on it yet.
    pub fn campaign_select_requested(&self) -> bool {
        self.game_exit
            .as_ref()
            .is_some_and(|state| state.campaign_select_requested)
    }

    /// Explicit availability only; unknown fresh-profile defaults remain unknown.
    pub fn campaign_progress(&self) -> Option<&Progress> {
        self.game_exit
            .as_ref()?
            .progress
            .as_ref()
            .map(|(progress, _)| progress)
    }

    /// Persisted profile bytes for menus and harnesses: the encoded mission
    /// availability exactly as stored. `None` when progress storage was never
    /// admitted; malformed state refuses instead of inventing unlocks.
    pub fn campaign_progress_bytes(&self) -> Option<Result<Vec<u8>, String>> {
        self.game_exit
            .as_ref()?
            .progress
            .as_ref()
            .map(|(progress, _)| {
                progress.encode().map_err(|detail| {
                    self.inner
                        .error(MISSION, Failure::CampaignProgress(detail))
                        .to_string()
                })
            })
    }

    /// Whether an `EndGame`/`ChangeLevel` request is still queued for the
    /// campaign driver to consume for unchanged-map advancement.
    pub fn has_pending_game_exit(&self) -> bool {
        self.game_exit
            .as_ref()
            .is_some_and(|state| !state.requests.is_empty())
    }

    /// Queued `ChangeLevel`/`EndGame` next-map targets in call order, for the
    /// campaign driver to consume for unchanged-map advancement. `None`
    /// entries came from `EndGame` and carry no target; the driver must not
    /// invent a next map for them.
    pub fn pending_game_exit_next_levels(&self) -> Vec<Option<String>> {
        self.game_exit.as_ref().map_or_else(Vec::new, |state| {
            state
                .requests
                .iter()
                .map(|request| request.next_level.clone())
                .collect()
        })
    }

    /// Verbatim source next-map request. This does not itself end or replace a session.
    pub fn next_level(&self) -> Option<&str> {
        self.game_exit.as_ref()?.next_level.as_deref()
    }

    /// Attach a bounded progress section before script execution. Saves must be atomic.
    pub fn admit_campaign_progress_storage(
        &mut self,
        storage: Arc<dyn Storage>,
    ) -> Result<(), Error> {
        let Some(state) = self.game_exit.as_ref().filter(|s| {
            s.admitted[1] || s.admitted[4] || s.admitted[7] || s.admitted[8] || s.admitted[9]
        }) else {
            return Ok(());
        };
        let fail = |detail| self.inner.error(MISSION, Failure::CampaignProgress(detail));
        if state.progress.is_some() {
            return Err(fail("progress storage already admitted".into()));
        }
        let profile = match storage
            .load(crate::campaign_progress::MAX_BYTES)
            .map_err(fail)?
        {
            Some(bytes) => Progress::decode(&bytes).map_err(fail)?,
            None => Progress::default(),
        };
        self.game_exit.as_mut().expect("checked admission").progress = Some((profile, storage));
        Ok(())
    }

    /// Requests recorded since the last take, in call order.
    pub fn game_exit_requests(&self) -> &[GameExitRequest] {
        self.game_exit
            .as_ref()
            .map_or(&[], |exits| exits.requests.as_slice())
    }

    pub fn take_game_exit_requests(&mut self) -> Vec<GameExitRequest> {
        self.game_exit
            .as_mut()
            .map_or_else(Vec::new, |exits| std::mem::take(&mut exits.requests))
    }

    pub(super) fn game_exit_native(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Option<Result<Value, Error>> {
        let state = self.game_exit.as_ref()?;
        if name == MISSION && state.admitted[1] {
            return Some(self.set_mission_available(args));
        }
        if name == CAMPAIGN && state.admitted[4] {
            return Some(self.set_campaign_available(args));
        }
        if name == NEXT_LEVEL && state.admitted[2] {
            return Some(self.set_next_level(args));
        }
        if name == CHANGE_LEVEL && state.admitted[3] {
            return Some(self.change_level(args));
        }
        if name == CAMPAIGN_SELECT && state.admitted[5] {
            return Some(self.force_campaign_select(args));
        }
        if name == DO_NOT_SAVE_REPLAY && state.admitted[6] {
            return Some(self.do_not_save_replay(args));
        }
        if name == TUTORIAL_CLEARED && state.admitted[7] {
            return Some(self.set_tutorial_cleared(args));
        }
        if name == OP_CINEMATIC && state.admitted[8] {
            return Some(self.set_cinematic_available(OP_CINEMATIC, true, args));
        }
        if name == ED_CINEMATIC && state.admitted[9] {
            return Some(self.set_cinematic_available(ED_CINEMATIC, false, args));
        }
        if name == SAVE_GAME_EXISTS && state.admitted[10] {
            return Some(self.save_game_exists(args));
        }
        if name == SAVE_GAME && state.admitted[11] {
            return Some(self.refuse_script_save(SAVE_GAME, args, 1));
        }
        if name == LOAD_GAME && state.admitted[12] {
            return Some(self.refuse_script_save(LOAD_GAME, args, 2));
        }
        if name == COPY_SAVE_GAME && state.admitted[13] {
            return Some(self.missing_save_bool(COPY_SAVE_GAME, args, 2));
        }
        if name == REMOVE_SAVE_DIR && state.admitted[14] {
            return Some(self.missing_save_bool(REMOVE_SAVE_DIR, args, 1));
        }
        if name != END_GAME || !state.admitted[0] {
            return None;
        }
        let [Value::Bool(score_screen)] = args else {
            return Some(Err(self.inner.error(
                END_GAME,
                Failure::ClockState("EndGame expects one boolean"),
            )));
        };
        let exits = self.game_exit.as_mut().expect("admitted game exit");
        if exits.requests.len() >= exits.max_pending {
            return Some(Err(self
                .inner
                .error(END_GAME, Failure::Budget("game exit requests"))));
        }
        if exits.requests.try_reserve(1).is_err() {
            return Some(Err(self.inner.error(END_GAME, Failure::Capacity)));
        }
        exits.requests.push(GameExitRequest {
            score_screen: *score_screen,
            next_level: None,
        });
        // The calling thread continues after EndGame, as in the original native.
        Some(Ok(Value::Null))
    }

    fn set_mission_available(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |detail| self.inner.error(MISSION, Failure::CampaignProgress(detail));
        let [
            Value::Int(campaign),
            Value::Int(mission),
            Value::Bool(available),
        ] = args
        else {
            return Err(fail("campaign, mission and availability required".into()));
        };
        let (profile, storage) = self
            .game_exit
            .as_mut()
            .and_then(|s| s.progress.as_mut())
            .ok_or_else(|| fail("progress storage is not admitted".into()))?;
        if profile.mission_available(*campaign, *mission) == Some(*available) {
            return Ok(Value::Null);
        }
        let mut next = profile.clone();
        next.set(*campaign, *mission, *available).map_err(fail)?;
        let bytes = next.encode().map_err(fail)?;
        storage.save(&bytes).map_err(fail)?;
        *profile = next;
        Ok(Value::Null)
    }

    fn set_campaign_available(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |detail| {
            self.inner
                .error(CAMPAIGN, Failure::CampaignProgress(detail))
        };
        let [Value::Int(campaign), Value::Bool(available)] = args else {
            return Err(fail("campaign and availability required".into()));
        };
        let (profile, storage) = self
            .game_exit
            .as_mut()
            .and_then(|s| s.progress.as_mut())
            .ok_or_else(|| fail("progress storage is not admitted".into()))?;
        if profile.campaign_available(*campaign) == Some(*available) {
            return Ok(Value::Null);
        }
        let mut next = profile.clone();
        next.set_campaign(*campaign, *available).map_err(fail)?;
        let bytes = next.encode().map_err(fail)?;
        storage.save(&bytes).map_err(fail)?;
        *profile = next;
        Ok(Value::Null)
    }

    fn set_tutorial_cleared(&mut self, args: &[Value]) -> Result<Value, Error> {
        let fail = |detail| {
            self.inner
                .error(TUTORIAL_CLEARED, Failure::CampaignProgress(detail))
        };
        let [Value::Bool(cleared)] = args else {
            return Err(fail("tutorial cleared boolean required".into()));
        };
        let (profile, storage) = self
            .game_exit
            .as_mut()
            .and_then(|s| s.progress.as_mut())
            .ok_or_else(|| fail("progress storage is not admitted".into()))?;
        if profile.tutorial_cleared() == Some(*cleared) {
            return Ok(Value::Null);
        }
        let mut next = profile.clone();
        next.set_tutorial_cleared(*cleared);
        let bytes = next.encode().map_err(fail)?;
        storage.save(&bytes).map_err(fail)?;
        *profile = next;
        Ok(Value::Null)
    }

    fn set_cinematic_available(
        &mut self,
        name: &str,
        opening: bool,
        args: &[Value],
    ) -> Result<Value, Error> {
        let fail = |detail| self.inner.error(name, Failure::CampaignProgress(detail));
        let [Value::Int(campaign), Value::Bool(available)] = args else {
            return Err(fail("campaign and availability required".into()));
        };
        let (profile, storage) = self
            .game_exit
            .as_mut()
            .and_then(|s| s.progress.as_mut())
            .ok_or_else(|| fail("progress storage is not admitted".into()))?;
        let current = if opening {
            profile.op_cinematic_available(*campaign)
        } else {
            profile.ed_cinematic_available(*campaign)
        };
        if current == Some(*available) {
            return Ok(Value::Null);
        }
        let mut next = profile.clone();
        if opening {
            next.set_op_cinematic(*campaign, *available).map_err(fail)?;
        } else {
            next.set_ed_cinematic(*campaign, *available).map_err(fail)?;
        }
        let bytes = next.encode().map_err(fail)?;
        storage.save(&bytes).map_err(fail)?;
        *profile = next;
        Ok(Value::Null)
    }

    /// `SaveGameExists` (`0x4a5d90`): no script-saved-game filesystem store is admitted
    /// in this host (`docs/re-notes/script-saved-games.md`), so every query reports `false`
    /// without probing the host filesystem.
    fn save_game_exists(&self, args: &[Value]) -> Result<Value, Error> {
        match args {
            [Value::Str(_)] | [Value::Null] => Ok(Value::Bool(false)),
            _ => Err(self.inner.error(
                SAVE_GAME_EXISTS,
                Failure::ClockState("SaveGameExists expects one string"),
            )),
        }
    }

    /// `SaveGame` (`0x4a5c50`) / `LoadGame` (`0x4a2690`): refuse explicitly instead of
    /// pretending to persist or reload game state (`docs/re-notes/script-saved-games.md`).
    fn refuse_script_save(
        &self,
        name: &str,
        args: &[Value],
        expected_args: usize,
    ) -> Result<Value, Error> {
        let shape_ok = matches!(
            (expected_args, args),
            (1, [Value::Str(_) | Value::Null]) | (2, [Value::Str(_) | Value::Null, Value::Bool(_)])
        );
        if !shape_ok {
            return Err(self.inner.error(
                name,
                Failure::CampaignProgress("unexpected argument shape".into()),
            ));
        }
        Err(self.inner.error(
            name,
            Failure::CampaignProgress(
                "script saved-game store is not admitted by this host".into(),
            ),
        ))
    }

    /// `CopySaveGame` (`0x48ae30`) / `RemoveSaveDirectory` (`0x4a5220`): without an admitted
    /// script-saved-game store, report `false` without probing or modifying the host filesystem.
    fn missing_save_bool(
        &self,
        name: &str,
        args: &[Value],
        expected_args: usize,
    ) -> Result<Value, Error> {
        let shape_ok = matches!(
            (expected_args, args),
            (1, [Value::Str(_) | Value::Null])
                | (
                    2,
                    [Value::Str(_) | Value::Null, Value::Str(_) | Value::Null]
                )
        );
        if !shape_ok {
            return Err(self.inner.error(
                name,
                Failure::CampaignProgress("unexpected argument shape".into()),
            ));
        }
        Ok(Value::Bool(false))
    }

    fn change_level(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [Value::Str(map), Value::Bool(score_screen)] = args else {
            return Err(self.inner.error(
                CHANGE_LEVEL,
                Failure::ClockState("ChangeLevel expects a map name and boolean"),
            ));
        };
        let next_level = self.bounded_map(CHANGE_LEVEL, map)?;
        let exits = self.game_exit.as_mut().expect("admitted change level");
        if exits.requests.len() >= exits.max_pending {
            return Err(self
                .inner
                .error(CHANGE_LEVEL, Failure::Budget("game exit requests")));
        }
        if exits.requests.try_reserve(1).is_err() {
            return Err(self.inner.error(CHANGE_LEVEL, Failure::Capacity));
        }
        exits.requests.push(GameExitRequest {
            score_screen: *score_screen,
            next_level: Some(next_level),
        });
        // The host returns to the VM caller after queueing the request.
        Ok(Value::Null)
    }

    /// The original native (`0x48fc50`) jumps to `0x5ac290`, which closes and deletes the
    /// replay file being recorded. No replay is recorded here (the score screen's Save
    /// Replay is refused for that reason), so there is nothing to discard.
    fn do_not_save_replay(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [] = args else {
            return Err(self.inner.error(
                DO_NOT_SAVE_REPLAY,
                Failure::ClockState("DoNotSaveReplay takes no arguments"),
            ));
        };
        Ok(Value::Null)
    }

    fn force_campaign_select(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [] = args else {
            return Err(self.inner.error(
                CAMPAIGN_SELECT,
                Failure::ClockState("ForceCampaignSelectScreen takes no arguments"),
            ));
        };
        self.game_exit
            .as_mut()
            .expect("admitted campaign select")
            .campaign_select_requested = true;
        Ok(Value::Null)
    }

    fn set_next_level(&mut self, args: &[Value]) -> Result<Value, Error> {
        let [Value::Str(map)] = args else {
            return Err(self
                .inner
                .error(NEXT_LEVEL, Failure::ClockState("one map name required")));
        };
        let value = self.bounded_map(NEXT_LEVEL, map)?;
        self.game_exit
            .as_mut()
            .expect("admitted next level")
            .next_level = (!value.is_empty()).then_some(value);
        Ok(Value::Null)
    }

    fn bounded_map(&self, name: &str, map: impl AsRef<[u8]>) -> Result<String, Error> {
        let fail = |detail| self.inner.error(name, Failure::CampaignProgress(detail));
        let map = map.as_ref();
        if map.len() > crate::campaign_progress::MAX_BYTES || map.contains(&0) {
            return Err(fail("next-map name byte policy or embedded NUL".into()));
        }
        let map =
            std::str::from_utf8(map).map_err(|why| fail(format!("next-map path UTF8: {why}")))?;
        let mut value = String::new();
        value
            .try_reserve_exact(map.len())
            .map_err(|e| fail(e.to_string()))?;
        value.push_str(map);
        Ok(value)
    }
}

#[cfg(test)]
#[path = "game_exit_tests.rs"]
mod tests;
