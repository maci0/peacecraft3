use super::{context, context_with_wts, rules, slots_rule};
use crate::campaign_flee_policy::FleePolicy;
use crate::campaign_new_heroes_policy::NewHeroesPolicy;
use crate::campaign_targeting_policy::TargetingPolicy;
use crate::map_admission::ParsedMapContext;
use crate::neutral_player::{ContextProblem, NeutralError, RuleProblem};
use crate::playercolor_host::{
    EnumHost, Failure, Limits, MapConfigBudget, ObjectHost, PlayerAdmissionError, PlayerBudget,
};
use pcx_script::{HandleId, Host, Value};
use std::sync::Arc;

#[path = "boolexpr_combinators_tests.rs"]
mod boolexpr_combinators;
#[path = "player_local_tests.rs"]
mod local_player;
#[path = "message_host_tests.rs"]
mod messages;

#[test]
fn replacement_counts_keep_signed_values_and_canonical_context_lifecycle() {
    let (mut host, ctx) = campaign_host();
    let first = player(&mut host, 0);
    let second = player(&mut host, 1);
    assert_eq!(host.campaign_replacement_count(id(&first)).unwrap(), None);
    assert!(host.set_ai_replacement_count(0, 17).is_err());
    for field in [0, 1, 7] {
        let mut policy = crate::campaign_mode_policy::CampaignModePolicy::fixture();
        policy.replacement_count_field = field;
        assert!(host.admit_campaign_mode(&ctx, policy).is_err());
        assert_eq!(host.campaign_replacement_count(id(&first)).unwrap(), None);
    }
    host.admit_campaign_mode(
        &ctx,
        crate::campaign_mode_policy::CampaignModePolicy::fixture(),
    )
    .unwrap();
    assert!(host.set_ai_replacement_count(0, 17).is_err());
    assert!(host.activate_campaign_ai_player(0).unwrap());
    assert!(host.activate_campaign_ai_player(1).unwrap());
    host.set_ai_replacement_count(1, -29).unwrap();
    for count in [0, -1, i32::MIN, i32::MAX, 17] {
        host.set_ai_replacement_count(0, count).unwrap();
        assert_eq!(
            host.campaign_replacement_count(id(&first)).unwrap(),
            Some(count)
        );
        assert_eq!(
            host.campaign_replacement_count(id(&second)).unwrap(),
            Some(-29)
        );
        assert_eq!(host.campaign_ai_mode(id(&first)).unwrap(), None);
    }
    assert!(!host.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        host.campaign_replacement_count(id(&first)).unwrap(),
        Some(17)
    );
    assert!(host.set_ai_replacement_count(3, 33).is_err());
    assert!(
        host.campaign_replacement_count(HandleId::new(
            std::num::NonZeroU64::new(u64::MAX).unwrap()
        ))
        .is_err()
    );
    host.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(host.campaign_replacement_count(id(&first)).unwrap(), None);
    assert!(host.set_ai_replacement_count(0, 21).is_err());
    assert_eq!(
        host.campaign_replacement_count(id(&second)).unwrap(),
        Some(-29)
    );
    assert!(host.activate_campaign_ai_player(0).unwrap());
    assert_eq!(host.campaign_replacement_count(id(&first)).unwrap(), None);
}

const COMMON: &str = "type agent extends handle\ntype player extends agent\ntype timer extends agent\ntype placement extends handle\ntype playercolor extends handle\ntype racepreference extends handle\ntype mapcontrol extends handle\nconstant native GetBJMaxPlayerSlots takes nothing returns integer\nnative CreateTimer takes nothing returns timer\nnative DestroyTimer takes timer t returns nothing\nconstant native ConvertPlacement takes integer i returns placement\nconstant native ConvertPlayerColor takes integer i returns playercolor\nconstant native ConvertRacePref takes integer i returns racepreference\nconstant native ConvertMapControl takes integer i returns mapcontrol\nnative SetMapName takes string name returns nothing\nnative SetMapDescription takes string description returns nothing\nnative SetPlayers takes integer n returns nothing\nnative SetTeams takes integer n returns nothing\nnative GetPlayers takes nothing returns integer\nnative GetTeams takes nothing returns integer\nnative SetGamePlacement takes placement p returns nothing\nconstant native GetGamePlacement takes nothing returns placement\nnative DefineStartLocation takes integer i, real x, real y returns nothing\nconstant native GetStartLocationX takes integer i returns real\nconstant native GetStartLocationY takes integer i returns real\nconstant native Player takes integer number returns player\nconstant native GetPlayerId takes player p returns integer\nnative SetPlayerTeam takes player p, integer team returns nothing\nnative GetPlayerTeam takes player p returns integer\nnative SetPlayerStartLocation takes player p, integer index returns nothing\nnative ForcePlayerStartLocation takes player p, integer index returns nothing\nnative GetPlayerStartLocation takes player p returns integer\nnative SetPlayerColor takes player p, playercolor c returns nothing\nnative GetPlayerColor takes player p returns playercolor\nnative SetPlayerRacePreference takes player p, racepreference r returns nothing\nnative SetPlayerRaceSelectable takes player p, boolean b returns nothing\nnative GetPlayerSelectable takes player p returns boolean\nnative SetPlayerController takes player p, mapcontrol c returns nothing\nnative GetPlayerController takes player p returns mapcontrol\nnative SetPlayerName takes player p, string name returns nothing\nnative GetPlayerName takes player p returns string\nnative SetPlayerOnScoreScreen takes player p, boolean b returns nothing\nglobals\nconstant placement P = ConvertPlacement(7)\nconstant playercolor C = ConvertPlayerColor(37)\nconstant racepreference R = ConvertRacePref(-5)\nconstant mapcontrol M = ConvertMapControl(91)\nendglobals\n";
fn enums(ctx: &ParsedMapContext, handles: usize) -> EnumHost {
    EnumHost::checked_selected(
        ctx.scripts.shared_program(),
        &ctx.map_digest.label,
        &[
            "ConvertPlacement",
            "ConvertPlayerColor",
            "ConvertRacePref",
            "ConvertMapControl",
        ],
        Limits {
            max_handles: handles,
            admission_steps: 1000,
            expression_depth: 16,
            expression_work: 1000,
        },
    )
    .unwrap()
}
fn object(ctx: &ParsedMapContext, handles: usize) -> ObjectHost {
    ObjectHost::checked(enums(ctx, handles))
        .unwrap()
        .with_map_config(MapConfigBudget {
            text_bytes: 128,
            start_locations: 2,
        })
        .unwrap()
}
fn budget() -> PlayerBudget {
    PlayerBudget {
        max_slots: 12,
        name_bytes: 6,
    }
}
fn host() -> ObjectHost {
    let ctx = context(300, COMMON, "// no globals", "synthetic:players");
    object(&ctx, 16)
        .with_players(ctx, slots_rule(301, -3, 9), budget())
        .unwrap()
}
fn player(h: &mut ObjectHost, number: i32) -> Value {
    h.native("Player", &[Value::Int(number)]).unwrap()
}
fn id(v: &Value) -> HandleId {
    let Value::Handle(id) = v else {
        panic!("player handle")
    };
    *id
}

fn campaign_host() -> (ObjectHost, Arc<ParsedMapContext>) {
    let ctx = context(300, COMMON, "// no globals", "synthetic:campaign-flee");
    let h = object(&ctx, 16)
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap();
    (h, ctx)
}

#[test]
fn fresh_colors_cover_lazy_neutral_slots_preserve_explicit_assignments_and_refuse_atomically() {
    let mut h = host();
    let last = i32::try_from(h.player_slots().unwrap()).unwrap() - 1;
    let first = player(&mut h, 0);
    let explicit = h.native("ConvertPlayerColor", &[Value::Int(37)]).unwrap();
    h.native("SetPlayerColor", &[first.clone(), explicit.clone()])
        .unwrap();
    let rule = crate::player_default_colors::Rules::fixture(slots_rule(301, -3, 9).image_sha256());
    let mut wrong = rule.clone();
    wrong.image_sha256[0] ^= 1;
    let before = h.inner().handles();
    assert!(h.admit_default_player_colors(&wrong).is_err());
    assert_eq!(h.inner().handles(), before);
    h.admit_default_player_colors(&rule).unwrap();
    assert_eq!(h.native("GetPlayerColor", &[first]).unwrap(), explicit);
    let neutral = player(&mut h, last);
    let color = h.native("GetPlayerColor", &[neutral]).unwrap();
    let mapped = last + 9;
    assert_eq!(h.inner().player_color(id(&color)).unwrap(), mapped);
    assert_eq!(
        h.native("ConvertPlayerColor", &[Value::Int(mapped)])
            .unwrap(),
        color
    );
    assert!(h.admit_default_player_colors(&rule).is_err());
    let ctx = context(300, COMMON, "// no globals", "synthetic:colors-capacity");
    let mut small = object(&ctx, 4)
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap();
    let before = small.inner().handles();
    assert!(small.admit_default_player_colors(&rule).is_err());
    assert_eq!(small.inner().handles(), before);
    assert!(
        small
            .native("ConvertPlayerColor", &[Value::Int(mapped)])
            .is_err()
    );
}

#[test]
fn campaign_flee_admission_requires_matching_context_and_refuses_duplicates() {
    let (mut h, ctx) = campaign_host();
    let owner = player(&mut h, 0);
    let other = context(
        300,
        COMMON,
        "// no globals",
        "synthetic:campaign-flee-other",
    );
    let mut first = FleePolicy::fixture();
    first.units_flee_default = false;
    assert!(h.admit_campaign_flee(&other, first.clone()).is_err());
    assert!(h.campaign_flee_policy().is_none());

    h.admit_campaign_flee(&ctx, first.clone()).unwrap();
    h.activate_campaign_ai_player(0).unwrap();
    h.set_ai_units_flee(0, true).unwrap();
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), Some(true));

    let mut second = first.clone();
    second.units_flee_default = true;
    second.minimum_move_speed += 1.0;
    assert!(h.admit_campaign_flee(&ctx, second).is_err());
    assert_eq!(
        h.campaign_flee_policy().unwrap().units_flee_default,
        first.units_flee_default
    );
    assert_eq!(
        h.campaign_flee_policy().unwrap().minimum_move_speed,
        first.minimum_move_speed
    );
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), Some(true));
}

#[test]
fn campaign_flee_unadmitted_and_inactive_players_do_not_grow_the_registry() {
    let (mut h, ctx) = campaign_host();
    let owner = player(&mut h, 0);
    assert!(h.campaign_flee_policy().is_none());
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), None);
    assert!(h.set_ai_units_flee(0, true).is_err());
    assert!(!h.activate_campaign_ai_player(0).unwrap());

    let mut policy = FleePolicy::fixture();
    policy.units_flee_default = false;
    h.admit_campaign_flee(&ctx, policy.clone()).unwrap();
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), None);
    let error = h.set_ai_units_flee(0, true).unwrap_err().to_string();
    assert!(error.contains("SetUnitsFlee"), "{error}");

    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        h.campaign_flee_enabled(id(&owner)).unwrap(),
        Some(policy.units_flee_default)
    );
}

#[test]
fn heroes_flee_is_explicit_per_player_and_rejected_masks_do_not_backfill() {
    let (mut h, ctx) = campaign_host();
    let first = player(&mut h, 0);
    let second = player(&mut h, 1);
    h.admit_campaign_targeting(&ctx, TargetingPolicy::fixture())
        .unwrap();
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert!(h.activate_campaign_ai_player(1).unwrap());
    assert_eq!(h.campaign_heroes_flee_enabled(id(&first)).unwrap(), None);
    assert!(h.set_ai_heroes_flee(0, true).is_err());

    let policy = FleePolicy::fixture();
    for (units, heroes) in [
        (0, policy.context_heroes_flee_mask),
        (3, policy.context_heroes_flee_mask),
        (policy.context_units_flee_mask, 0),
        (policy.context_units_flee_mask, 3),
        (
            policy.context_units_flee_mask,
            policy.context_units_flee_mask,
        ),
    ] {
        let mut malformed = policy.clone();
        malformed.context_units_flee_mask = units;
        malformed.context_heroes_flee_mask = heroes;
        assert!(h.admit_campaign_flee(&ctx, malformed).is_err());
        assert!(h.campaign_flee_policy().is_none());
        assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), None);
        assert_eq!(h.campaign_heroes_flee_enabled(id(&first)).unwrap(), None);
    }

    h.admit_campaign_flee(&ctx, policy).unwrap();
    assert_eq!(h.campaign_heroes_flee_enabled(id(&first)).unwrap(), None);
    assert_eq!(h.campaign_heroes_flee_enabled(id(&second)).unwrap(), None);
    h.set_ai_heroes_flee(0, true).unwrap();
    h.set_ai_heroes_flee(1, false).unwrap();
    assert_eq!(
        h.campaign_heroes_flee_enabled(id(&first)).unwrap(),
        Some(true)
    );
    assert_eq!(
        h.campaign_heroes_flee_enabled(id(&second)).unwrap(),
        Some(false)
    );
    assert!(!h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        h.campaign_heroes_flee_enabled(id(&first)).unwrap(),
        Some(true)
    );
    h.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(h.campaign_heroes_flee_enabled(id(&first)).unwrap(), None);
}

#[test]
fn groups_flee_uses_existing_players_and_refuses_overlapping_policy_before_backfill() {
    let (mut h, ctx) = campaign_host();
    let first = player(&mut h, 0);
    let second = player(&mut h, 1);
    h.admit_campaign_targeting(&ctx, TargetingPolicy::fixture())
        .unwrap();
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert!(h.activate_campaign_ai_player(1).unwrap());
    h.set_ai_target_heroes(0, true).unwrap();
    let policy = FleePolicy::fixture();
    for (units, heroes, groups) in [
        (
            0,
            policy.context_heroes_flee_mask,
            policy.context_groups_flee_mask,
        ),
        (
            policy.context_units_flee_mask,
            3,
            policy.context_groups_flee_mask,
        ),
        (
            policy.context_units_flee_mask,
            policy.context_heroes_flee_mask,
            0,
        ),
        (
            policy.context_units_flee_mask,
            policy.context_heroes_flee_mask,
            3,
        ),
        (
            policy.context_units_flee_mask,
            policy.context_heroes_flee_mask,
            policy.context_units_flee_mask,
        ),
        (
            policy.context_units_flee_mask,
            policy.context_heroes_flee_mask,
            policy.context_heroes_flee_mask,
        ),
    ] {
        let mut malformed = policy.clone();
        malformed.context_units_flee_mask = units;
        malformed.context_heroes_flee_mask = heroes;
        malformed.context_groups_flee_mask = groups;
        assert!(h.admit_campaign_flee(&ctx, malformed).is_err());
        assert!(h.campaign_flee_policy().is_none());
        assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), None);
        assert_eq!(h.campaign_groups_flee_enabled(id(&first)).unwrap(), None);
        assert_eq!(
            h.campaign_targeting_enabled(id(&first)).unwrap(),
            Some(true)
        );
    }
    assert!(h.set_ai_groups_flee(0, true).is_err());
    assert!(h.set_ai_groups_flee(3, true).is_err());
    assert!(h.player_identity(3).is_none());

    h.admit_campaign_flee(&ctx, policy).unwrap();
    let error = h.set_ai_groups_flee(3, true).unwrap_err().to_string();
    assert!(error.contains("SetGroupsFlee"), "{error}");
    assert!(h.player_identity(3).is_none());
    assert_eq!(h.campaign_groups_flee_enabled(id(&first)).unwrap(), None);
    assert_eq!(h.campaign_groups_flee_enabled(id(&second)).unwrap(), None);
    h.set_ai_units_flee(0, true).unwrap();
    h.set_ai_heroes_flee(0, false).unwrap();
    h.set_ai_groups_flee(0, true).unwrap();
    h.set_ai_groups_flee(1, false).unwrap();
    assert_eq!(
        h.campaign_groups_flee_enabled(id(&first)).unwrap(),
        Some(true)
    );
    assert_eq!(
        h.campaign_groups_flee_enabled(id(&second)).unwrap(),
        Some(false)
    );
    let timer = h.native("CreateTimer", &[]).unwrap();
    let handles = h.inner().handles();
    assert!(h.campaign_groups_flee_enabled(id(&timer)).is_err());
    assert_eq!(h.inner().handles(), handles);
    assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), Some(true));
    assert_eq!(
        h.campaign_heroes_flee_enabled(id(&first)).unwrap(),
        Some(false)
    );
    assert_eq!(
        h.campaign_targeting_enabled(id(&first)).unwrap(),
        Some(true)
    );
    assert!(!h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        h.campaign_groups_flee_enabled(id(&first)).unwrap(),
        Some(true)
    );
    h.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(h.campaign_groups_flee_enabled(id(&first)).unwrap(), None);
    assert_eq!(
        h.campaign_groups_flee_enabled(id(&second)).unwrap(),
        Some(false)
    );
}

#[test]
fn activation_without_policies_still_refuses_an_invalid_player_without_state_growth() {
    let (mut h, _) = campaign_host();
    assert!(h.player_identity(3).is_none());
    let handles = h.inner().handles();
    let error = h.activate_campaign_ai_player(3).unwrap_err().to_string();
    assert!(error.contains("StartCampaignAI"), "{error}");
    assert!(error.contains("player is not admitted"), "{error}");
    assert!(h.player_identity(3).is_none());
    assert_eq!(h.inner().handles(), handles);

    let owner = player(&mut h, 0);
    assert!(!h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), None);
}

#[test]
fn campaign_flee_activation_requires_an_existing_player_without_minting_one() {
    let (mut h, ctx) = campaign_host();
    h.admit_campaign_flee(&ctx, FleePolicy::fixture()).unwrap();
    assert!(h.player_identity(3).is_none());
    let error = h.activate_campaign_ai_player(3).unwrap_err().to_string();
    assert!(error.contains("player is not admitted"), "{error}");
    assert!(h.player_identity(3).is_none());

    let owner = player(&mut h, 3);
    assert_eq!(h.campaign_flee_enabled(id(&owner)).unwrap(), None);
    assert!(h.activate_campaign_ai_player(3).unwrap());

    let timer = h.native("CreateTimer", &[]).unwrap();
    let handles = h.inner().handles();
    assert!(h.campaign_flee_enabled(id(&timer)).is_err());
    assert_eq!(h.inner().handles(), handles);
}

#[test]
fn campaign_flags_follow_independent_admission_and_repeat_activation() {
    let (mut h, ctx) = campaign_host();
    let first = player(&mut h, 0);
    let second = player(&mut h, 1);
    let targeting = TargetingPolicy::fixture();
    let mut flee = FleePolicy::fixture();
    flee.units_flee_default = false;

    h.admit_campaign_targeting(&ctx, targeting.clone()).unwrap();
    assert!(h.activate_campaign_ai_player(0).unwrap());
    h.set_ai_target_heroes(0, true).unwrap();
    assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), None);

    h.admit_campaign_flee(&ctx, flee.clone()).unwrap();
    assert_eq!(
        h.campaign_flee_enabled(id(&first)).unwrap(),
        Some(flee.units_flee_default)
    );
    assert_eq!(
        h.campaign_targeting_enabled(id(&first)).unwrap(),
        Some(true)
    );

    assert!(!h.activate_campaign_ai_player(0).unwrap());
    h.set_ai_units_flee(0, true).unwrap();
    assert!(!h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), Some(true));
    assert_eq!(
        h.campaign_targeting_enabled(id(&first)).unwrap(),
        Some(true)
    );

    assert!(h.activate_campaign_ai_player(1).unwrap());
    assert_eq!(
        h.campaign_flee_enabled(id(&second)).unwrap(),
        Some(flee.units_flee_default)
    );
    assert_eq!(
        h.campaign_targeting_enabled(id(&second)).unwrap(),
        Some(targeting.target_heroes_default)
    );

    h.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(h.campaign_flee_enabled(id(&first)).unwrap(), None);
    assert_eq!(h.campaign_targeting_enabled(id(&first)).unwrap(), None);
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        h.campaign_flee_enabled(id(&first)).unwrap(),
        Some(flee.units_flee_default)
    );
    assert_eq!(
        h.campaign_targeting_enabled(id(&first)).unwrap(),
        Some(targeting.target_heroes_default)
    );
}

#[test]
fn campaign_setters_report_their_own_native_context() {
    let (mut h, ctx) = campaign_host();
    let _owner = player(&mut h, 0);
    h.admit_campaign_targeting(&ctx, TargetingPolicy::fixture())
        .unwrap();
    let error = h.set_ai_target_heroes(0, true).unwrap_err().to_string();
    assert!(error.contains("SetTargetHeroes"), "{error}");
    assert!(!error.contains("SetUnitsFlee"), "{error}");

    h.admit_campaign_flee(&ctx, FleePolicy::fixture()).unwrap();
    let error = h.set_ai_units_flee(0, true).unwrap_err().to_string();
    assert!(error.contains("SetUnitsFlee"), "{error}");
    assert!(!error.contains("SetTargetHeroes"), "{error}");
}
#[test]
fn campaign_new_heroes_admission_requires_matching_context_and_refuses_duplicates() {
    let (mut h, ctx) = campaign_host();
    let owner = player(&mut h, 0);
    let other = context(
        300,
        COMMON,
        "// no globals",
        "synthetic:campaign-new-heroes-other",
    );
    let first = NewHeroesPolicy::fixture();
    assert!(h.admit_campaign_new_heroes(&other, first.clone()).is_err());
    assert!(h.campaign_new_heroes_policy().is_none());

    h.admit_campaign_new_heroes(&ctx, first.clone()).unwrap();
    assert_eq!(
        h.campaign_new_heroes_policy().unwrap().context_mask,
        first.context_mask
    );
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(h.campaign_new_heroes_enabled(id(&owner)).unwrap(), None);
    h.set_ai_new_heroes(0, true).unwrap();
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&owner)).unwrap(),
        Some(true)
    );

    assert!(h.admit_campaign_new_heroes(&ctx, first.clone()).is_err());
    assert_eq!(
        h.campaign_new_heroes_policy().unwrap().image_sha256,
        first.image_sha256
    );
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&owner)).unwrap(),
        Some(true)
    );
}

#[test]
fn campaign_mode_admission_is_atomic_and_players_retire_independently() {
    use crate::campaign_mode_policy::CampaignModePolicy;
    let (mut host, ctx) = campaign_host();
    let a = player(&mut host, 0);
    let b = player(&mut host, 1);
    assert!(host.set_ai_campaign_mode(0).is_err());
    let other = context(300, COMMON, "// no globals", "synthetic:other-mode");
    assert!(
        host.admit_campaign_mode(&other, CampaignModePolicy::fixture())
            .is_err()
    );
    for mask in [0, 3] {
        let mut policy = CampaignModePolicy::fixture();
        policy.context_mask = mask;
        assert!(host.admit_campaign_mode(&ctx, policy).is_err());
        assert!(host.campaign_mode_policy().is_none());
    }
    let mut policy = CampaignModePolicy::fixture();
    policy.campaign_mode = false;
    host.admit_campaign_mode(&ctx, policy.clone()).unwrap();
    assert!(host.set_ai_campaign_mode(0).is_err());
    host.activate_campaign_ai_player(0).unwrap();
    host.activate_campaign_ai_player(1).unwrap();
    assert_eq!(host.campaign_ai_mode(id(&a)).unwrap(), None);
    host.set_ai_campaign_mode(0).unwrap();
    assert_eq!(host.campaign_ai_mode(id(&a)).unwrap(), Some(false));
    assert_eq!(host.campaign_ai_mode(id(&b)).unwrap(), None);
    assert!(host.admit_campaign_mode(&ctx, policy).is_err());
    host.set_ai_campaign_mode(1).unwrap();
    host.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(host.campaign_ai_mode(id(&a)).unwrap(), None);
    assert_eq!(host.campaign_ai_mode(id(&b)).unwrap(), Some(false));
}

#[test]
fn campaign_new_heroes_admission_refuses_invalid_context_masks_without_writing() {
    let (mut h, ctx) = campaign_host();
    for mask in [0, 0x3, 0x60] {
        let mut policy = NewHeroesPolicy::fixture();
        policy.context_mask = mask;
        assert!(h.admit_campaign_new_heroes(&ctx, policy).is_err());
        assert!(h.campaign_new_heroes_policy().is_none());
    }
}

#[test]
fn campaign_new_heroes_unadmitted_and_inactive_players_do_not_grow_the_registry() {
    let (mut h, ctx) = campaign_host();
    let owner = player(&mut h, 0);
    assert!(h.campaign_new_heroes_policy().is_none());
    assert_eq!(h.campaign_new_heroes_enabled(id(&owner)).unwrap(), None);
    assert!(h.set_ai_new_heroes(0, true).is_err());
    assert!(!h.activate_campaign_ai_player(0).unwrap());

    h.admit_campaign_new_heroes(&ctx, NewHeroesPolicy::fixture())
        .unwrap();
    assert_eq!(h.campaign_new_heroes_enabled(id(&owner)).unwrap(), None);
    let error = h.set_ai_new_heroes(0, true).unwrap_err().to_string();
    assert!(error.contains("SetNewHeroes"), "{error}");

    let timer = h.native("CreateTimer", &[]).unwrap();
    let handles = h.inner().handles();
    assert!(h.campaign_new_heroes_enabled(id(&timer)).is_err());
    assert_eq!(h.inner().handles(), handles);

    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(h.campaign_new_heroes_enabled(id(&owner)).unwrap(), None);
    h.set_ai_new_heroes(0, true).unwrap();
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&owner)).unwrap(),
        Some(true)
    );
    h.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(h.campaign_new_heroes_enabled(id(&owner)).unwrap(), None);
}

#[test]
fn campaign_new_heroes_flags_are_isolated_and_inactive_refusal_keeps_peer_state() {
    let (mut h, ctx) = campaign_host();
    let first = player(&mut h, 0);
    let second = player(&mut h, 1);
    h.admit_campaign_new_heroes(&ctx, NewHeroesPolicy::fixture())
        .unwrap();
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert!(h.activate_campaign_ai_player(1).unwrap());
    h.set_ai_new_heroes(0, true).unwrap();
    h.set_ai_new_heroes(1, false).unwrap();
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&first)).unwrap(),
        Some(true)
    );
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&second)).unwrap(),
        Some(false)
    );

    h.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(h.campaign_new_heroes_enabled(id(&first)).unwrap(), None);
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&second)).unwrap(),
        Some(false)
    );
    assert!(h.set_ai_new_heroes(0, true).is_err());
    assert_eq!(
        h.campaign_new_heroes_enabled(id(&second)).unwrap(),
        Some(false)
    );
    assert!(h.activate_campaign_ai_player(0).unwrap());
    assert_eq!(h.campaign_new_heroes_enabled(id(&first)).unwrap(), None);
}

#[test]
fn campaign_new_heroes_setter_reports_its_own_native_context() {
    let (mut h, ctx) = campaign_host();
    let _owner = player(&mut h, 0);
    h.admit_campaign_new_heroes(&ctx, NewHeroesPolicy::fixture())
        .unwrap();
    let error = h.set_ai_new_heroes(0, true).unwrap_err().to_string();
    assert!(error.contains("SetNewHeroes"), "{error}");
    assert!(!error.contains("SetTargetHeroes"), "{error}");
    assert!(!error.contains("SetUnitsFlee"), "{error}");
}

#[test]
fn slot_domain_is_derived_from_the_approved_rule_and_selected_word() {
    for (word, count) in [(300, 6), (301, 9), (u32::MAX, 9)] {
        let ctx = context(word, COMMON, "// map", "slot-word");
        let mut h = object(&ctx, 16)
            .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
            .unwrap();
        assert_eq!(h.player_slots(), Some(count));
        assert!(Arc::ptr_eq(h.player_context().unwrap(), &ctx));
        let last = player(&mut h, count as i32 - 1);
        assert_eq!(
            h.native("GetPlayerId", std::slice::from_ref(&last))
                .unwrap(),
            Value::Int(count as i32 - 1)
        );
        let handles = h.inner().handles();
        for outside in [-1, count as i32, i32::MAX] {
            assert!(h.native("Player", &[Value::Int(outside)]).is_err());
        }
        assert_eq!(h.inner().handles(), handles);
    }
}
#[test]
fn repeated_player_calls_alias_one_identity_distinct_from_other_arena_families() {
    let mut h = host();
    let a = player(&mut h, 2);
    let b = player(&mut h, 4);
    let color = h.native("ConvertPlayerColor", &[Value::Int(37)]).unwrap();
    let timer = h.native("CreateTimer", &[]).unwrap();
    assert_eq!(player(&mut h, 2), a);
    assert_ne!(a, b);
    assert_ne!(a, color);
    assert_ne!(a, timer);
    assert_eq!(h.player_settings(id(&a)).unwrap().number, 2);
    assert_eq!(h.inner().kind(id(&a)).unwrap(), "player");
    assert!(h.native("GetPlayerId", &[timer]).is_err());
    assert!(h.native("GetPlayerId", &[color]).is_err());
}
#[test]
fn no_player_settings_are_fabricated_before_their_authored_assignments() {
    let mut h = host();
    let p = player(&mut h, 0);
    for native in [
        "GetPlayerTeam",
        "GetPlayerStartLocation",
        "GetPlayerColor",
        "GetPlayerSelectable",
        "GetPlayerController",
        "GetPlayerName",
    ] {
        assert!(
            h.native(native, std::slice::from_ref(&p))
                .unwrap_err()
                .contains("unset")
        );
    }
    let settings = h.player_settings(id(&p)).unwrap();
    assert!(settings.race_preference.is_none() && settings.on_score_screen.is_none());
    assert!(!settings.start_is_forced);
}
#[test]
fn typed_symbolic_settings_roundtrip_without_clamping_or_cross_family_casts() {
    let mut h = host();
    let p = player(&mut h, 0);
    let color = h.native("ConvertPlayerColor", &[Value::Int(37)]).unwrap();
    let race = h.native("ConvertRacePref", &[Value::Int(-5)]).unwrap();
    let control = h.native("ConvertMapControl", &[Value::Int(91)]).unwrap();
    for (native, value) in [
        ("SetPlayerColor", color.clone()),
        ("SetPlayerRacePreference", race.clone()),
        ("SetPlayerController", control.clone()),
    ] {
        assert_eq!(h.native(native, &[p.clone(), value]).unwrap(), Value::Null);
    }
    assert_eq!(
        h.native("GetPlayerColor", std::slice::from_ref(&p))
            .unwrap(),
        color
    );
    assert_eq!(
        h.native("GetPlayerController", std::slice::from_ref(&p))
            .unwrap(),
        control
    );
    assert!(h.native("SetPlayerColor", &[p.clone(), race]).is_err());
    assert_eq!(
        h.native("GetPlayerColor", std::slice::from_ref(&p))
            .unwrap(),
        color
    );
    h.native("SetPlayerTeam", &[p.clone(), Value::Int(8)])
        .unwrap();
    assert_eq!(
        h.native("GetPlayerTeam", std::slice::from_ref(&p)).unwrap(),
        Value::Int(8)
    );
    assert!(
        h.native("SetPlayerTeam", &[p.clone(), Value::Int(-1)])
            .is_err()
    );
    h.native("SetPlayerRaceSelectable", &[p.clone(), Value::Bool(false)])
        .unwrap();
    h.native("SetPlayerOnScoreScreen", &[p.clone(), Value::Bool(true)])
        .unwrap();
    assert_eq!(
        h.native("GetPlayerSelectable", std::slice::from_ref(&p))
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.player_settings(id(&p)).unwrap().on_score_screen,
        Some(true)
    );
}
#[test]
fn starts_require_defined_coordinates_and_force_marks_occupancy_without_moving_units() {
    let mut h = host();
    let p = player(&mut h, 0);
    assert!(
        h.native("SetPlayerStartLocation", &[p.clone(), Value::Int(7)])
            .is_err()
    );
    h.native(
        "DefineStartLocation",
        &[Value::Int(7), Value::Real(-0.), Value::Real(8.25)],
    )
    .unwrap();
    h.native("SetPlayerStartLocation", &[p.clone(), Value::Int(7)])
        .unwrap();
    assert!(!h.start_location_occupied(7).unwrap());
    h.native("ForcePlayerStartLocation", &[p.clone(), Value::Int(7)])
        .unwrap();
    assert!(h.start_location_occupied(7).unwrap());
    assert_eq!(
        h.native("GetPlayerStartLocation", std::slice::from_ref(&p))
            .unwrap(),
        Value::Int(7)
    );
    assert!(
        h.native("ForcePlayerStartLocation", &[p.clone(), Value::Int(9)])
            .is_err()
    );
    assert!(h.start_location_occupied(7).unwrap());
    assert!(h.start_location_occupied(9).is_err());
    assert_eq!(
        h.map_config().unwrap().start_locations[0].x.to_bits(),
        (-0.0f32).to_bits()
    );
}
#[test]
fn occupancy_refuses_an_unadmitted_player_domain_or_undefined_start() {
    let ctx = context(300, COMMON, "// map", "occupancy");
    assert!(object(&ctx, 16).start_location_occupied(7).is_err());
    assert!(host().start_location_occupied(7).is_err());
}

#[test]
fn name_budget_is_aggregate_utf8_and_failed_replacements_preserve_both_players() {
    let mut h = host();
    let a = player(&mut h, 0);
    let b = player(&mut h, 1);
    h.native("SetPlayerName", &[a.clone(), Value::Str("éé".into())])
        .unwrap();
    h.native("SetPlayerName", &[b.clone(), Value::Str("ok".into())])
        .unwrap();
    assert!(
        h.native("SetPlayerName", &[a.clone(), Value::Str("abcde".into())])
            .is_err()
    );
    assert_eq!(
        h.native("GetPlayerName", std::slice::from_ref(&a)).unwrap(),
        Value::Str("éé".into())
    );
    assert_eq!(
        h.native("GetPlayerName", std::slice::from_ref(&b)).unwrap(),
        Value::Str("ok".into())
    );
    h.native("SetPlayerName", &[a, Value::Str(String::new().into())])
        .unwrap();
    h.native("SetPlayerName", &[b.clone(), Value::Str("abcdef".into())])
        .unwrap();
    assert_eq!(
        h.native("GetPlayerName", &[b]).unwrap(),
        Value::Str("abcdef".into())
    );
}
#[test]
fn native_arguments_and_unowned_or_unknown_player_handles_refuse() {
    let ctx = context(300, COMMON, "// map", "unowned-player");
    let mut e = enums(&ctx, 16);
    let reserved = Value::Handle(e.reserve_identity("player").unwrap());
    let mut h = ObjectHost::checked(e)
        .unwrap()
        .with_players(ctx, slots_rule(301, -3, 9), budget())
        .unwrap();
    assert!(h.native("GetPlayerId", &[reserved]).is_err());
    let p = player(&mut h, 0);
    for args in [
        vec![],
        vec![Value::Null],
        vec![Value::Int(0)],
        vec![p.clone(), Value::Int(0)],
    ] {
        assert!(h.native("GetPlayerId", &args).is_err());
    }
    for args in [
        vec![],
        vec![Value::Real(0.)],
        vec![Value::Int(0), Value::Int(1)],
    ] {
        assert!(h.native("Player", &args).is_err());
    }
    let unknown = Value::Handle(HandleId::new(std::num::NonZeroU64::new(u64::MAX).unwrap()));
    assert!(
        h.native("SetPlayerTeam", &[unknown, Value::Int(0)])
            .is_err()
    );
    assert!(
        h.native("GetPlayerSlotState", &[p])
            .unwrap_err()
            .contains("unsupported")
    );
}
#[test]
fn handle_capacity_failure_does_not_orphan_or_replace_player_state() {
    let ctx = context(300, COMMON, "// map", "capacity");
    let mut h = object(&ctx, 5)
        .with_players(ctx, slots_rule(301, -3, 9), budget())
        .unwrap();
    for (native, value) in [
        ("ConvertPlacement", 7),
        ("ConvertPlayerColor", 37),
        ("ConvertRacePref", -5),
        ("ConvertMapControl", 91),
    ] {
        h.native(native, &[Value::Int(value)]).unwrap();
    }
    let a = player(&mut h, 0);
    assert!(h.native("Player", &[Value::Int(1)]).is_err());
    assert_eq!(player(&mut h, 0), a);
    assert_eq!(h.inner().handles(), 5);
    assert_eq!(h.player_settings(id(&a)).unwrap().number, 0);
}
#[test]
fn different_program_changed_metadata_missing_witness_or_wrong_rule_are_not_admitted() {
    let ctx = context(300, COMMON, "// A", "context-A");
    let other = context(300, COMMON, "// B", "context-B");
    assert!(
        object(&ctx, 16)
            .with_players(other, slots_rule(301, -3, 9), budget())
            .is_err()
    );
    assert!(matches!(
        object(&ctx, 16).with_players(Arc::clone(&ctx), rules(), budget()),
        Err(PlayerAdmissionError::Source(NeutralError::Rule(
            RuleProblem::Binding
        )))
    ));
    let mut changed = context(300, COMMON, "// map", "changed-metadata");
    Arc::get_mut(&mut changed).unwrap().world.info.constant_b = Some(301);
    assert!(matches!(
        object(&changed, 16).with_players(changed, slots_rule(301, -3, 9), budget()),
        Err(PlayerAdmissionError::Source(NeutralError::Context {
            problem: ContextProblem::ChangedInfo,
            ..
        }))
    ));
    let mut missing = context(300, COMMON, "// map", "missing-witness");
    Arc::get_mut(&mut missing).unwrap().admission_witness = None;
    assert!(matches!(
        object(&missing, 16).with_players(missing, slots_rule(301, -3, 9), budget()),
        Err(PlayerAdmissionError::Source(NeutralError::Context {
            problem: ContextProblem::MissingAdmission,
            ..
        }))
    ));
}
#[test]
fn slot_and_name_limits_are_checked_before_domain_or_state_allocation() {
    let ctx = context(300, COMMON, "// map", "limits");
    assert!(
        object(&ctx, 16)
            .with_players(
                Arc::clone(&ctx),
                slots_rule(301, -3, 9),
                PlayerBudget {
                    max_slots: 5,
                    name_bytes: 6
                }
            )
            .is_err()
    );
    assert!(
        object(&ctx, 16)
            .with_players(
                Arc::clone(&ctx),
                slots_rule(301, -3, 9),
                PlayerBudget {
                    max_slots: 12,
                    name_bytes: usize::MAX
                }
            )
            .is_err()
    );
    assert!(
        object(&ctx, 16)
            .with_players(Arc::clone(&ctx), slots_rule(301, -3, -9), budget())
            .is_err()
    );
    let mut empty = object(&ctx, 16)
        .with_players(ctx, slots_rule(301, 0, 0), budget())
        .unwrap();
    assert_eq!(empty.player_slots(), Some(0));
    assert!(empty.native("Player", &[Value::Int(0)]).is_err());
    assert_eq!(empty.inner().handles(), 0);
}
#[test]
fn exact_player_signatures_and_script_function_overrides_are_required() {
    for common in [
        COMMON.replace("constant native Player", "native Player"),
        COMMON.replace(
            "GetPlayerId takes player p returns integer",
            "GetPlayerId takes player p returns real",
        ),
        COMMON.replace(
            "SetPlayerColor takes player p, playercolor c",
            "SetPlayerColor takes player p, racepreference c",
        ),
        COMMON.replace("type player extends agent", "type player extends handle"),
    ] {
        let ctx = context(300, &common, "// map", "bad-player-contract");
        assert!(
            object(&ctx, 16)
                .with_players(ctx, slots_rule(301, -3, 9), budget())
                .is_err()
        );
    }
    let ctx = context(
        300,
        COMMON,
        "function Player takes integer n returns player\nreturn null\nendfunction\n",
        "overridden-player",
    );
    assert!(
        object(&ctx, 16)
            .with_players(ctx, slots_rule(301, -3, 9), budget())
            .is_err()
    );
}

#[test]
fn owned_vm_retains_selected_context_localization_and_player_globals_across_calls() {
    let map = "globals\nplayer A = Player(5)\nplayer B = Player(5)\nendglobals\nfunction config takes nothing returns nothing\ncall SetPlayerName(A, \"TRIGSTR_9\")\ncall SetPlayerTeam(A, 2)\nendfunction\n";
    let ctx = context_with_wts(
        300,
        COMMON,
        map,
        "localized-player",
        Some(b"STRING 9\r\n{\r\nName\r\n}\r\n"),
    );
    let mut retained = Arc::clone(&ctx);
    let host = object(&ctx, 16)
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap();
    assert!(Arc::get_mut(&mut retained).is_none());
    let mut vm = Arc::clone(&ctx.scripts).owned_vm(host);
    assert!(Arc::ptr_eq(vm.host().inner.player_context().unwrap(), &ctx));
    drop(ctx);
    drop(retained);
    vm.init_globals().unwrap();
    assert_eq!(vm.global("A"), vm.global("B"));
    vm.call("config", &[]).unwrap();
    let p = vm.global("A");
    assert_eq!(
        vm.host()
            .inner
            .native("GetPlayerName", std::slice::from_ref(&p))
            .unwrap(),
        Value::Str("Name".into())
    );
    assert_eq!(
        vm.host()
            .inner
            .native("GetPlayerTeam", std::slice::from_ref(&p))
            .unwrap(),
        Value::Int(2)
    );
    let handles = vm.host().inner.inner().handles();
    vm.init_globals().unwrap();
    assert_eq!(vm.host().inner.inner().handles(), handles);
}

#[test]
fn a_map_cannot_ambiguously_redeclare_player_in_another_source() {
    let ctx = context(
        300,
        COMMON,
        "constant native Player takes integer number returns player\n",
        "ambiguous-player",
    );
    assert!(
        matches!(object(&ctx, 16).with_players(ctx, slots_rule(301, -3, 9), budget()),
        Err(PlayerAdmissionError::Contract(e)) if e.failure == Failure::Source)
    );
}

#[path = "player_tech_tests.rs"]
mod player_tech;

#[path = "player_research_tests.rs"]
mod player_research;

#[path = "destructable_host_tests.rs"]
mod destructable_creation;

#[path = "unit_host_tests.rs"]
mod unit_creation;

#[path = "trigger_host_tests.rs"]
mod trigger_admission;

#[path = "player_alliance_tests.rs"]
mod player_alliance;

#[path = "player_state_request_tests.rs"]
mod player_state_requests;

#[path = "force_host_tests.rs"]
mod forces;

#[path = "startup_settings_tests.rs"]
mod startup_settings;

#[path = "player_slots_tests.rs"]
mod slot_states;

#[path = "player_controllers_tests.rs"]
mod current_controllers;

#[path = "player_current_research_tests.rs"]
mod current_research;

#[path = "player_ability_tests.rs"]
mod player_ability;

#[path = "stock_host_tests.rs"]
mod stock_slots;

#[path = "terrain_pathing_host_tests.rs"]
mod terrain_pathing;

#[path = "player_handicap_host_tests.rs"]
mod handicap;

#[path = "dialog_host_tests.rs"]
mod script_dialogs;

#[path = "player_removal_tests.rs"]
mod player_removal;

#[test]
fn slow_chopping_admission_and_setter_refusals_preserve_existing_state() {
    use crate::campaign_slow_chopping_policy::SlowChoppingPolicy;
    let (mut host, ctx) = campaign_host();
    let owner = player(&mut host, 0);
    assert!(host.set_ai_slow_chopping(0, true).is_err());
    assert!(!host.activate_campaign_ai_player(0).unwrap());
    let other = context(300, COMMON, "// map", "other-chopping-map");
    assert!(
        host.admit_campaign_slow_chopping(&other, SlowChoppingPolicy::fixture())
            .is_err()
    );
    for mask in [0, 3, 0x80, 0x100] {
        let mut policy = SlowChoppingPolicy::fixture();
        policy.context_mask = mask;
        assert!(host.admit_campaign_slow_chopping(&ctx, policy).is_err());
        assert!(host.campaign_slow_chopping_policy().is_none());
    }
    for damage in [f32::NAN, f32::INFINITY, -1.0, 0.0] {
        let mut policy = SlowChoppingPolicy::fixture();
        policy.tree_damage = damage;
        assert!(host.admit_campaign_slow_chopping(&ctx, policy).is_err());
        assert!(host.campaign_slow_chopping_policy().is_none());
    }
    let mut policy = SlowChoppingPolicy::fixture();
    policy.deposit_lumber = 0;
    assert!(host.admit_campaign_slow_chopping(&ctx, policy).is_err());
    assert!(host.campaign_slow_chopping_policy().is_none());
    host.admit_campaign_slow_chopping(&ctx, SlowChoppingPolicy::fixture())
        .unwrap();
    assert!(host.set_ai_slow_chopping(0, true).is_err());
    assert!(host.activate_campaign_ai_player(0).unwrap());
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&owner)).unwrap(),
        None
    );
    host.set_ai_slow_chopping(0, true).unwrap();
    assert!(!host.activate_campaign_ai_player(0).unwrap());
    assert!(
        host.admit_campaign_slow_chopping(&ctx, SlowChoppingPolicy::fixture())
            .is_err()
    );
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&owner)).unwrap(),
        Some(true)
    );
    let timer = host.native("CreateTimer", &[]).unwrap();
    assert!(host.campaign_slow_chopping_enabled(id(&timer)).is_err());
    assert!(host.set_ai_slow_chopping(-1, false).is_err());
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&owner)).unwrap(),
        Some(true)
    );
}

#[test]
fn slow_chopping_players_and_lifecycles_are_independent() {
    use crate::campaign_slow_chopping_policy::SlowChoppingPolicy;
    let (mut host, ctx) = campaign_host();
    let a = player(&mut host, 0);
    let b = player(&mut host, 1);
    host.admit_campaign_slow_chopping(&ctx, SlowChoppingPolicy::fixture())
        .unwrap();
    for number in [0, 1] {
        assert!(host.activate_campaign_ai_player(number).unwrap());
    }
    host.set_ai_slow_chopping(0, true).unwrap();
    host.set_ai_slow_chopping(1, false).unwrap();
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&a)).unwrap(),
        Some(true)
    );
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&b)).unwrap(),
        Some(false)
    );
    host.deactivate_campaign_ai_player(0).unwrap();
    assert_eq!(host.campaign_slow_chopping_enabled(id(&a)).unwrap(), None);
    assert!(host.set_ai_slow_chopping(0, false).is_err());
    assert_eq!(
        host.campaign_slow_chopping_enabled(id(&b)).unwrap(),
        Some(false)
    );
    assert!(host.activate_campaign_ai_player(0).unwrap());
    assert_eq!(host.campaign_slow_chopping_enabled(id(&a)).unwrap(), None);
}

#[path = "leaderboard_host_tests.rs"]
mod leaderboards;

#[test]
fn unset_camera_target_reads_the_local_players_assigned_start_location() {
    use pcx_objects::editor::camera::GameCamera;
    let common = format!(
        "{COMMON}\
type location extends agent
type camerafield extends handle
type camerasetup extends handle
constant native ConvertCameraField takes integer i returns camerafield
constant native GetLocalPlayer takes nothing returns player
native TimerStart takes timer t, real timeout, boolean periodic, code handler returns nothing
native TimerGetElapsed takes timer t returns real
native TimerGetRemaining takes timer t returns real
native TimerGetTimeout takes timer t returns real
native GetExpiredTimer takes nothing returns timer
native CreateCameraSetup takes nothing returns camerasetup
native CameraSetupSetField takes camerasetup s, camerafield f, real v, real d returns nothing
native CameraSetupSetDestPosition takes camerasetup s, real x, real y, real d returns nothing
native PanCameraToTimed takes real x, real y, real d returns nothing
constant native GetCameraTargetPositionX takes nothing returns real
constant native GetCameraTargetPositionY takes nothing returns real
globals
constant camerafield CAMERA_FIELD_TARGET_DISTANCE = ConvertCameraField(0)
constant camerafield CAMERA_FIELD_FARZ = ConvertCameraField(1)
constant camerafield CAMERA_FIELD_ANGLE_OF_ATTACK = ConvertCameraField(2)
constant camerafield CAMERA_FIELD_FIELD_OF_VIEW = ConvertCameraField(3)
constant camerafield CAMERA_FIELD_ROTATION = ConvertCameraField(5)
constant camerafield CAMERA_FIELD_ZOFFSET = ConvertCameraField(6)
endglobals
"
    );
    let ctx = context(300, &common, "// map", "camera-start");
    let mut h = ObjectHost::checked(
        EnumHost::checked_selected(
            ctx.scripts.shared_program(),
            &ctx.map_digest.label,
            &[
                "ConvertPlacement",
                "ConvertPlayerColor",
                "ConvertRacePref",
                "ConvertMapControl",
                "ConvertCameraField",
            ],
            Limits {
                max_handles: 64,
                admission_steps: 1000,
                expression_depth: 16,
                expression_work: 1000,
            },
        )
        .unwrap(),
    )
    .unwrap()
    .with_map_config(MapConfigBudget {
        text_bytes: 128,
        start_locations: 4,
    })
    .unwrap()
    .with_timer_runtime(100.0)
    .unwrap()
    .with_camera_setups(8)
    .unwrap()
    .with_players(ctx.clone(), slots_rule(301, -3, 9), budget())
    .unwrap();
    h.admit_camera_view(&GameCamera {
        angle_of_attack: 304.0,
        field_of_view: 70.0,
        rotation: 90.0,
        distance: 1650.0,
        far_z: 5000.0,
        height: 0.0,
        forward_rate: 3000.0,
        strafe_rate: 3000.0,
    })
    .unwrap();
    let point = |h: &mut ObjectHost| {
        (
            h.native("GetCameraTargetPositionX", &[]),
            h.native("GetCameraTargetPositionY", &[]),
        )
    };
    assert!(point(&mut h).0.is_err(), "no start location still refuses");
    let define = |h: &mut ObjectHost, index: i32, x: f32, y: f32| {
        h.native(
            "DefineStartLocation",
            &[Value::Int(index), Value::Real(x), Value::Real(y)],
        )
        .unwrap();
    };
    define(&mut h, 0, 10.0, 20.0);
    define(&mut h, 4, 50.0, 60.0);
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(10.0)), Ok(Value::Real(20.0)))
    );
    h.admit_local_player(&ctx, 1).unwrap();
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(10.0)), Ok(Value::Real(20.0))),
        "an undefined player index keeps the lowest start location"
    );
    define(&mut h, 1, 30.0, 40.0);
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(30.0)), Ok(Value::Real(40.0)))
    );
    let owner = player(&mut h, 1);
    h.native("SetPlayerStartLocation", &[owner, Value::Int(4)])
        .unwrap();
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(50.0)), Ok(Value::Real(60.0)))
    );
    assert_eq!(h.camera_target(), Some([50.0, 60.0]));
    h.native(
        "PanCameraToTimed",
        &[Value::Real(150.0), Value::Real(60.0), Value::Real(2.0)],
    )
    .unwrap();
    assert_eq!(h.camera_target(), Some([50.0, 60.0]));
    assert!(h.next_timer_expiry(101.0, &mut 8).unwrap().is_none());
    assert_eq!(h.camera_target(), Some([100.0, 60.0]));
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(100.0)), Ok(Value::Real(60.0)))
    );
    assert!(h.next_timer_expiry(102.0, &mut 8).unwrap().is_none());
    assert_eq!(
        point(&mut h),
        (Ok(Value::Real(150.0)), Ok(Value::Real(60.0)))
    );
}

#[test]
fn is_player_race_pref_set_masks_bit_0x40_and_handles_null_player() {
    let common = format!(
        "{}\n\
constant native IsPlayerRacePrefSet takes player whichPlayer, racepreference pref returns boolean\n\
globals\n\
constant racepreference RP_HUMAN = ConvertRacePref(1)\n\
constant racepreference RP_ORC = ConvertRacePref(2)\n\
constant racepreference RP_USER = ConvertRacePref(64)\n\
constant racepreference RP_ORC_USER = ConvertRacePref(66)\n\
endglobals\n",
        COMMON
    );
    let ctx = context(300, &common, "// map", "synthetic:race-pref");
    let mut h = ObjectHost::checked(enums(&ctx, 32))
        .unwrap()
        .with_players(Arc::clone(&ctx), slots_rule(301, -3, 9), budget())
        .unwrap();
    let p0 = h.native("Player", &[Value::Int(0)]).unwrap();
    let rp_human = h.native("ConvertRacePref", &[Value::Int(1)]).unwrap();
    let rp_orc = h.native("ConvertRacePref", &[Value::Int(2)]).unwrap();
    let rp_user = h.native("ConvertRacePref", &[Value::Int(64)]).unwrap();
    let rp_orc_user = h.native("ConvertRacePref", &[Value::Int(66)]).unwrap();
    // Null player returns false (`0x499660`).
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[Value::Null, rp_human.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    // Unset race preference refuses explicitly instead of fabricating 0.
    assert!(
        h.native("IsPlayerRacePrefSet", &[p0.clone(), rp_human.clone()])
            .is_err()
    );
    // Set ORC|0x40, then overwrite with HUMAN: bit 0x40 stays preserved (`0x4a9720`),
    // while `IsPlayerRacePrefSet` masks out bit 0x40 (`0x49966d`).
    h.native("SetPlayerRacePreference", &[p0.clone(), rp_orc_user])
        .unwrap();
    assert_eq!(h.player_settings(id(&p0)).unwrap().race_pref_bits, Some(66));
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[p0.clone(), rp_orc.clone()])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[p0.clone(), rp_user.clone()])
            .unwrap(),
        Value::Bool(false)
    );
    h.native("SetPlayerRacePreference", &[p0.clone(), rp_human.clone()])
        .unwrap();
    assert_eq!(h.player_settings(id(&p0)).unwrap().race_pref_bits, Some(65));
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[p0.clone(), rp_human])
            .unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[p0.clone(), rp_orc])
            .unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        h.native("IsPlayerRacePrefSet", &[p0, rp_user]).unwrap(),
        Value::Bool(false)
    );
}
