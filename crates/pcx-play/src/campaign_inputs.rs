//! Prepare the existing startup factory from the admitted source reader.
use crate::campaign_assets;
use crate::{map_admission::ParsedMapContext, map_startup_host::*, scripts::AssetIdentity};
use pcx_assets::Resolver;
use pcx_objects::editor::{
    EditorReadLimits, SlkId,
    defaults::{DefaultTables, Family, Identity},
};
use pcx_sim::world::ObjectCatalog;
use std::sync::Arc;

/// Map sources startup preparation reads from the admitted map. The application builds this from
/// its map bindings; `map_bytes` is the exact catalog map those bindings selected.
pub struct MapSources {
    pub map_label: String,
    pub map_bytes: Arc<[u8]>,
    pub catalog_identity: AssetIdentity,
    pub catalog: Arc<dyn ObjectCatalog + Send + Sync>,
}

/// Client identity of the selected executable image. The version is the SHA-256 of the exact
/// bytes, the same digest the placement, activity and settings readers admit by hash.
pub fn client_identity(image: &[u8], source: &str) -> AssetIdentity {
    let digest: String = crate::neutral_player::sha256(image)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    AssetIdentity {
        source: source.into(),
        edition: "selected campaign client".into(),
        version: format!("sha256 {digest}"),
    }
}

/// Zoom index the application camera also selects for its near clip.
const GAME_CAMERA_ZOOM: usize = 0;

/// How the new game was started: the selected edition and, when decoded, the launch route.
#[derive(Clone, Copy, Debug)]
pub struct Launch {
    pub expansion: bool,
    pub route: Option<crate::game_type_rules::LaunchRoute>,
}

/// Fresh single-player policy: the sole authored human slot is the local client.
/// Explicit seed and selected edition are game inputs, not map-derived defaults.
#[cfg_attr(
    feature = "profile-cpu",
    tracing::instrument(skip_all, target = "pcx_cpu", name = "startup.new_game")
)]
pub fn prepare_new_game(
    context: &Arc<ParsedMapContext>,
    map_sources: &MapSources,
    reader: &Resolver,
    image: &[u8],
    client: AssetIdentity,
    seed: i32,
    launch: Launch,
) -> Result<MapStartupInputs, String> {
    let mut humans = context.world.info.human_players();
    let local = humans
        .next()
        .ok_or("fresh campaign has no authored human slot")?;
    if humans.next().is_some() {
        return Err("fresh campaign requires an explicit choice among multiple human slots".into());
    }
    let local = i32::try_from(local.number()).map_err(|_| "local player number")?;
    let mut inputs = prepare(context, map_sources, reader, image, client.clone())?;
    if let Some(source) = inputs.ai_source.as_mut() {
        let players = context
            .world
            .info
            .players
            .iter()
            .map(|player| i32::try_from(player.number()).map_err(|_| "AI player number"))
            .collect::<Result<Vec<_>, _>>()?;
        source.melee_difficulty =
            Some(crate::campaign_ai::melee_difficulty::Rules::read(image)?.fresh_input(players)?);
    }
    let settings = crate::campaign_client::fresh_settings(image, client.clone())?;
    let placement_rules = crate::campaign_client::placement_rules(image, client.clone())?;
    let weather = reader
        .resolve_bounded("TerrainArt/Weather.slk", 4 << 20)
        .map_err(|e| e.to_string())?;
    let (_, weather_origin) =
        campaign_assets::identity(&weather, &context.sources.map.edition, 16 << 10)?;
    let (x, y) = context.terrain.origin();
    let cell = placement_rules.cell_size();
    let world_bounds = [
        x,
        y,
        x + context.world.pathing.width as f32 * cell,
        y + context.world.pathing.height as f32 * cell,
    ];
    inputs.world_bounds = Some(world_bounds);
    inputs.weather = Some(crate::weather::Input {
        catalog: crate::weather::Catalog::read(&weather.bytes, weather_origin, 4 << 20, 10000)?,
        initial_enabled: crate::weather::initial_enabled(image)?,
        world_bounds,
    });
    let triggers = crate::campaign_client::fresh_triggers(image, client.clone())?;
    let orders = Arc::new(crate::campaign_client::order_registry(
        image,
        client.clone(),
    )?);
    let activity = crate::campaign_client::unit_activity(image, client.clone(), &orders)?
        .with_heading(
            image,
            inputs
                .numeric
                .as_ref()
                .ok_or("unit heading numeric policy missing")?,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
        )?
        .with_patrol_leg(
            image,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
        )?
        .with_ai_move(
            image,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
        )?;
    let group_orders = crate::group_order_rules::Rules::reviewed_legacy(image, client.clone())?;
    let game_type = launch
        .route
        .map(|route| {
            crate::game_type_rules::Rules::reviewed_legacy(image, client.clone())
                .map(|rules| rules.selected(route))
        })
        .transpose()?;
    inputs.budgets.unit_in_range = Some(65536);
    inputs.trigger_runtime = Some(crate::playercolor_host::TriggerRuntimeInput {
        initial_enabled: triggers.initial_enabled,
        timer_event_global: conversion_global(
            context.scripts.program(),
            "ConvertGameEvent",
            triggers.timer_event,
        )?,
        max_timed_events: 65536,
        max_parked_threads: 65536,
    });
    let map = pcx_map::Map::parse(&map_sources.map_bytes).map_err(|e| e.to_string())?;
    // Upgrade overrides come from the admitted object overlays when present
    // (`war3map.w3q`), falling back to a direct member read for callers that
    // bypass admission. The overlay is exact bytes, never a guessed default.
    let edit_bytes: Option<Vec<u8>> = if context.object_overlays.contains_key("war3map.w3q") {
        None
    } else {
        map.extract_checked(
            &map_sources.map_label,
            "war3map.w3q",
            pcx_mpq::checked::ReadBudget {
                max_archive_bytes: 64 << 20,
                max_archive_table_bytes: 8 << 20,
                max_raw_packed_bytes: 4 << 20,
                max_decoded_bytes: 4 << 20,
            },
        )
        .map_err(|e| e.to_string())?
    };
    let stock_misc = reader
        .resolve_bounded("Units/MiscData.txt", 4 << 20)
        .map_err(|e| e.to_string())?;
    let (stock_label, _) =
        campaign_assets::identity(&stock_misc, &context.sources.map.edition, 16 << 10)?;
    let map_misc = map
        .extract_checked(
            &map_sources.map_label,
            "war3mapMisc.txt",
            pcx_mpq::checked::ReadBudget {
                max_archive_bytes: 64 << 20,
                max_archive_table_bytes: 8 << 20,
                max_raw_packed_bytes: 4 << 20,
                max_decoded_bytes: 4 << 20,
            },
        )
        .map_err(|e| e.to_string())?;
    let mut day_profiles = vec![(stock_label.as_str(), stock_misc.bytes.as_slice())];
    if let Some(bytes) = &map_misc {
        day_profiles.push((map_sources.map_label.as_str(), bytes.as_slice()));
    }
    inputs.unit_decay = Some(crate::unit_decay::Rules::read(
        image,
        &day_profiles,
        inputs
            .targeting_policy
            .as_ref()
            .ok_or("decay classifier absent")?,
        8 << 20,
    )?);
    let activity = activity.with_follow_profiles(&day_profiles, 8 << 20)?;
    inputs.resources = Some(crate::player_resources::Rules::discover(
        image,
        client.clone(),
        &day_profiles,
        crate::neutral_player::RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 8 << 20,
            sections: 96,
        },
    )?);
    let day_cycle = pcx_objects::editor::misc::DayCycle::read(&day_profiles, 8 << 20)?;
    let game_misc = reader
        .resolve_bounded("Units/MiscGame.txt", 4 << 20)
        .map_err(|e| e.to_string())?;
    let (game_label, _) =
        campaign_assets::identity(&game_misc, &context.sources.map.edition, 16 << 10)?;
    let mut game_profiles = vec![(game_label.as_str(), game_misc.bytes.as_slice())];
    if let Some(bytes) = &map_misc {
        game_profiles.push((map_sources.map_label.as_str(), bytes.as_slice()));
    }
    inputs.resources = inputs.resources.take().map(|rules| {
        rules.with_training_profiles(
            image,
            &game_profiles,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 8 << 20,
                sections: 96,
            },
        )
    });
    let construction = (|| {
        let program = context.scripts.program();
        let native = program
            .natives()
            .get("GetUnitState")
            .ok_or("construction requires selected GetUnitState")?;
        if program
            .natives()
            .get("CreateUnit")
            .is_none_or(|create| create.source != native.source)
        {
            return Err("construction common declaration sources differ".into());
        }
        let common = context
            .scripts
            .source(&native.source)
            .ok_or("construction common source is not retained")?;
        let numeric = inputs
            .numeric
            .as_ref()
            .ok_or("construction numeric policy is not admitted")?;
        if numeric.image_sha256() != &crate::neutral_player::sha256(image) {
            return Err("construction numeric/client identities differ".into());
        }
        crate::construction_rules::Rules::read(
            image,
            client.clone(),
            common.as_bytes(),
            context.sources.common.clone(),
            &game_profiles,
            crate::campaign_client::numeric_multiplication(image)?,
            crate::neutral_player::DiscoveryBudget {
                image: crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 8 << 20,
                    sections: 96,
                },
                registration_candidates: 100000,
                work_bytes: 256 << 20,
            },
        )
    })();
    inputs.resources = inputs
        .resources
        .take()
        .map(|rules| rules.with_construction_rules(construction));
    let activity = activity.with_move_speed_profiles(&game_profiles, 8 << 20)?;
    let hero = inputs
        .hero_skills
        .as_mut()
        .ok_or("hero XP requires hero admission")?;
    hero.rules = hero
        .rules
        .clone()
        .with_experience(image, &game_profiles, 8 << 20, 65536)?;
    let abilities = inputs
        .hero_skills
        .as_ref()
        .ok_or("inventory requires selected ability overlays")?
        .abilities
        .clone();
    inputs.inventory = Some(crate::inventory::Rules::read(
        Arc::clone(&inputs.defend.tables),
        abilities.clone(),
        Arc::clone(&orders),
        &game_profiles,
        8 << 20,
    )?);
    inputs.item_use = Some(crate::item_use_rules::Rules::new(
        Arc::clone(&inputs.defend.tables),
        abilities.clone(),
    ));
    inputs.inventory_powerup = Some(
        crate::inventory_powerup::Rules::read(
            Arc::clone(&inputs.defend.tables),
            abilities,
            image,
            client.clone(),
        )?
        .with_frost_slow(&game_profiles, 8 << 20)?
        .with_move_speed_stacking(&game_profiles, 8 << 20)?
        .with_life_steal_misc(&game_profiles, 8 << 20)?
        .with_aura_misc(&game_profiles, 8 << 20)?,
    );
    inputs.budgets.inventory = Some(crate::inventory::InventoryBudget {
        max_slots_per_unit: 4096,
        max_pending_orders: 65536,
    });
    let hero_vitals = pcx_objects::editor::misc::HeroVitals::read(&game_profiles, 8 << 20)?;
    let combat = pcx_objects::editor::misc::CombatRules::read(&game_profiles, 8 << 20)?;
    let attack_numeric = inputs
        .numeric
        .as_ref()
        .ok_or("attack timing numeric policy is not admitted")?;
    let attack_timing = crate::unit_activity::heading::attack_timing::Rules::read_image(
        image,
        crate::neutral_player::RuleInputBudget {
            image_bytes: 32 << 20,
            profile_bytes: 8 << 20,
            sections: 96,
        },
        attack_numeric,
        &day_profiles,
    )?;
    inputs.unit_guards = Some(UnitGuardsInput {
        native: crate::unit_guard_rules::Rules::reviewed_legacy(image, client.clone())?,
        source: combat.clone(),
    });
    let camera_config = reader
        .resolve_bounded("UI/MiscData.txt", 2 << 20)
        .map_err(|e| e.to_string())?;
    let game_camera = pcx_objects::editor::camera::game_camera(
        &camera_config.bytes,
        "UI/MiscData.txt",
        GAME_CAMERA_ZOOM,
        2 << 20,
    )?;
    let upgrades = match context.object_overlays.get("war3map.w3q") {
        Some(overlay) => overlay.clone(),
        None => edit_bytes
            .as_ref()
            .map(|bytes| {
                pcx_objects::ObjectFile::parse("war3map.w3q", bytes)
                    .map(|file| pcx_objects::editor::Overlay::of(&file))
                    .map_err(|e| e.to_string())
            })
            .transpose()?
            .unwrap_or_default(),
    };
    let initial_alliances =
        crate::player_alliance_rules::Rules::reviewed_legacy(image, client.clone())?;
    let research = crate::upgrade_research::Rules::read(
        image,
        client.clone(),
        &inputs.defend.tables,
        &upgrades,
        inputs.catalog.as_ref(),
        crate::upgrade_research::Budget {
            upgrades: 10000,
            modifications_per_upgrade: 4096,
        },
    )?;
    let participants = context
        .world
        .info
        .players()
        .iter()
        .filter(|p| {
            i32::try_from(p.number()).ok() == Some(local)
                || matches!(
                    p.control(),
                    pcx_map::info::CONTROLLER_COMPUTER
                        | pcx_map::info::CONTROLLER_COMPUTER_EASY
                        | pcx_map::info::CONTROLLER_COMPUTER_INSANE
                )
        })
        .map(|p| i32::try_from(p.number()).map_err(|_| "participant player number".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let default_difficulty_fallback =
        crate::default_difficulty_image::native_default_fallback(image)
            .map_err(|e| format!("GetDefaultDifficulty fallback: {e}"))?;
    let startup_random = crate::campaign_client::startup_random(image, client)?;
    inputs.post_config = PostConfigObservations {
        new_game: Some(NewGameInput {
            player_colors: Some(crate::player_default_colors::Rules::read(image)?),
            seed,
            initial_alliances: Some(initial_alliances),
            orders: Some(orders),
            activity: Some(activity),
            upgrades: upgrades.clone(),
            group_orders: Some(group_orders),
            game_type,
            research: Some(research),
            placement_rules: Some(placement_rules.with_footprint_geometry(
                crate::footprint_geometry::FootprintGeometry::read(image, &day_profiles, 8 << 20)?,
            )),
            blight_growth: Some(crate::terrain_blight::GrowthRules::reviewed_legacy(image)?),
            unit_range_event: Some("EVENT_UNIT_TARGET_IN_RANGE".into()),
            day_cycle: Some(day_cycle),
            game_camera: Some(game_camera),
            hero_vitals: Some(hero_vitals),
            combat: Some(combat),
            attack_timing: Some(attack_timing),
        }),
        startup_random: Some(startup_random),
        local_player: Some(local),
        participants: Some(participants),
        settings: Some(SettingsObservation {
            speed_global: conversion_global(
                context.scripts.program(),
                "ConvertGameSpeed",
                settings.speed,
            )?,
            fog_enabled: settings.fog_enabled,
            fog_mask_enabled: settings.fog_mask_enabled,
        }),
        // shortcut: no persisted profile choice; use the selected client's no-profile fallback.
        difficulty_global: Some(conversion_global(
            context.scripts.program(),
            "ConvertGameDifficulty",
            default_difficulty_fallback,
        )?),
        default_difficulty: Some(DefaultDifficultyObservation::NoProfile {
            native_fallback: default_difficulty_fallback,
        }),
        version_global: Some(
            if launch.expansion {
                "VERSION_FROZEN_THRONE"
            } else {
                "VERSION_REIGN_OF_CHAOS"
            }
            .into(),
        ),
        ..Default::default()
    };
    Ok(inputs)
}

/// Override the prepared session's game difficulty from an explicit menu selection
/// (`1` = `MAP_DIFFICULTY_NORMAL`, `2` = `MAP_DIFFICULTY_HARD` per `0x558033..0x5580b6`).
pub fn apply_selected_difficulty(
    inputs: &mut MapStartupInputs,
    context: &ParsedMapContext,
    difficulty: i32,
) -> Result<(), String> {
    if !matches!(difficulty, 1 | 2) {
        return Err(format!("unsupported campaign difficulty {difficulty}"));
    }
    inputs.post_config.difficulty_global = Some(conversion_global(
        context.scripts.program(),
        "ConvertGameDifficulty",
        difficulty,
    )?);
    Ok(())
}

fn conversion_global(
    program: &pcx_script::Program,
    conversion: &str,
    value: i32,
) -> Result<String, String> {
    use pcx_script::ast::{Expr, Literal};
    let native = program
        .natives()
        .get(conversion)
        .ok_or_else(|| format!("missing {conversion}"))?;
    let mut matches = program.globals().iter().filter(|global| {
        if !global.is_constant || global.array || global.source != native.source || global.ty.kind != native.ret.kind { return false; }
        let Some(Expr::Call { callee, args, .. }) = &global.init else { return false; };
        matches!((callee.as_ref(), args.as_slice()), (Expr::Ident(name, _), [Expr::Literal(Literal::Int(literal), _)]) if name.as_str()==conversion && literal.value == i64::from(value))
    });
    let name = matches
        .next()
        .ok_or_else(|| format!("missing source {conversion} global"))?
        .name
        .clone();
    if matches.next().is_some() {
        return Err(format!("ambiguous source {conversion} global"));
    }
    Ok(name)
}

#[cfg_attr(
    feature = "profile-cpu",
    tracing::instrument(skip_all, target = "pcx_cpu", name = "startup.inputs")
)]
pub fn prepare(
    context: &Arc<ParsedMapContext>,
    map_sources: &MapSources,
    reader: &Resolver,
    image: &[u8],
    client: AssetIdentity,
) -> Result<MapStartupInputs, String> {
    if context.sources.catalog != map_sources.catalog_identity
        || context.map_digest.hash != pcx_mpq::fnv1a64(&map_sources.map_bytes)
    {
        return Err("campaign preparation inputs differ from the admitted map/catalog".into());
    }
    let edition = &context.sources.map.edition;
    let tables = defaults(reader, &context.sources.catalog)?;
    let defend = defend_alias(&tables)?;
    let map = pcx_map::Map::parse(&map_sources.map_bytes).map_err(|e| e.to_string())?;
    let budget = pcx_mpq::checked::ReadBudget {
        max_archive_bytes: 64 << 20,
        max_archive_table_bytes: 8 << 20,
        max_raw_packed_bytes: 4 << 20,
        max_decoded_bytes: 4 << 20,
    };
    let map_misc = map
        .extract_checked(&map_sources.map_label, "war3mapMisc.txt", budget)
        .map_err(|e| e.to_string())?;
    let stock_misc = reader
        .resolve_bounded("Units/MiscGame.txt", 4 << 20)
        .map_err(|e| e.to_string())?;
    let (stock_label, _) = campaign_assets::identity(&stock_misc, edition, 16 << 10)?;
    let mut progression = vec![(stock_label.as_str(), stock_misc.bytes.as_slice())];
    if let Some(bytes) = &map_misc {
        progression.push((map_sources.map_label.as_str(), bytes.as_slice()));
    }
    let progression = pcx_objects::editor::hero::Progression::read(&progression, 8 << 20)?;
    // Ability overrides prefer the admitted overlays (`war3map.w3a`); buff
    // (`w3h`), doodad (`w3d`), destructable (`w3b`) and item/unit families are
    // retained in `object_overlays` for their own consumers. Direct member
    // reads remain only for callers that bypass admission.
    let abilities = match context.object_overlays.get("war3map.w3a") {
        Some(overlay) => overlay.clone(),
        None => {
            let ability_bytes = map
                .extract_checked(&map_sources.map_label, "war3map.w3a", budget)
                .map_err(|e| e.to_string())?;
            match ability_bytes {
                Some(bytes) => pcx_objects::editor::Overlay::of(
                    &pcx_objects::ObjectFile::parse("war3map.w3a", &bytes)
                        .map_err(|e| e.to_string())?,
                ),
                None => pcx_objects::editor::Overlay::default(),
            }
        }
    };
    let holy_light_art = holy_light_art(reader, &tables, &abilities)?;
    let camera_config = reader
        .resolve_bounded("UI/MiscData.txt", 2 << 20)
        .map_err(|e| e.to_string())?;
    let (camera_label, camera_origin) =
        campaign_assets::identity(&camera_config, edition, 16 << 10)?;
    let mut source = crate::campaign_client::read(
        image,
        client.clone(),
        &camera_config.bytes,
        camera_origin,
        progression,
    )?;
    let stock_root_misc = reader
        .resolve_bounded("Units/MiscData.txt", 4 << 20)
        .map_err(|e| e.to_string())?;
    let (stock_root_label, _) = campaign_assets::identity(&stock_root_misc, edition, 16 << 10)?;
    let mut root_profiles = vec![(stock_root_label.as_str(), stock_root_misc.bytes.as_slice())];
    if let Some(bytes) = &map_misc {
        root_profiles.push((map_sources.map_label.as_str(), bytes.as_slice()));
    }
    source.hero = source
        .hero
        .with_autocast(crate::autocast_rules::Rules::read(image, client.clone()))
        .with_morph(crate::unit_morph_rules::Rules::read(image, client.clone()))
        .with_root(
            crate::unit_root_rules::Rules::read(image, client.clone())
                .and_then(|rules| rules.with_root_profiles(&root_profiles, 8 << 20)),
        );
    source.hero = source.hero.with_mirror_image(
        crate::mirror_image_rules::Rules::read(image, client.clone())
            .and_then(|rules| rules.with_random(&source.random)),
    );
    let rules = NeutralRuleSet::discover_first_family(
        image,
        client.clone(),
        crate::neutral_player::DiscoveryBudget {
            image: crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 64 << 10,
                sections: 96,
            },
            registration_candidates: 100000,
            work_bytes: 256 << 20,
        },
    )
    .map_err(|e| e.to_string())?;
    let sound_budget = crate::sound_parameters::BanksBudget {
        banks: 64,
        table_bytes: 4 << 20,
        total_table_bytes: 64 << 20,
        coordinates: pcx_slq::CoordinateLimits {
            max_row: 10000,
            max_column: 256,
        },
        definitions: 4096,
        metadata_bytes: 1 << 20,
    };
    let sound_sources = campaign_assets::SoundSources::read(reader, edition, sound_budget)?;
    let label_budget = crate::label_sounds::Budget {
        table_bytes: 4 << 20,
        coordinates: sound_budget.coordinates,
        sounds: 128,
        resource_bytes: 64 << 20,
        total_resource_bytes: 128 << 20,
        metadata_bytes: 1 << 20,
    };
    let labels = sound_sources.empty_label_bank(label_budget)?;
    let constructors = vec![sound_sources.empty_label_bank(label_budget)?];
    let records = sound_sources.environments().to_vec();
    let sound_environments = if records.is_empty() {
        None
    } else {
        Some(crate::sound_environment::SoundEnvironmentInput {
            records,
            tables: crate::sound_environment::tables(image).map_err(|e| e.to_string())?,
        })
    };
    let item_classes =
        crate::item_class_table::derive(image, client.clone()).map_err(|e| e.to_string())?;
    let shop_table = crate::shop_table::derive(image, client.clone()).map_err(|e| e.to_string())?;
    let shop = crate::playercolor_host::ShopCapacity::new(shop_table);
    let item_sales = crate::item_sales::derive(&tables, &item_classes, client.clone())
        .map_err(|e| e.to_string())?;
    Ok(MapStartupInputs {
        regular_music_rules: None,
        thematic_music_rules: Some(crate::playercolor_host::ThematicMusicRules::read(image)?),
        regular_music_volume_rules: None,
        cached_unit_source_maps: cached_unit_source_maps(
            reader,
            &map_sources.map_label,
            &context.sources.map.source,
        )?,
        unit_decay: None,
        unit_blend: Some(crate::unit_blend::Rules::read(image)?),
        animation_rarity: Some(crate::unit_animation_rarity::Rules::read(
            image,
            client.clone(),
        )),
        item_visibility: Some(crate::item_visibility::Rules::read(image)?),
        preload: Some(crate::preload::Rules::read(image)?),
        world_bounds: None,
        weather: None,
        ally_colors: Some(crate::ally_color::Input {
            rules: crate::ally_color::Rules::read(image)?,
            palette: crate::ally_color::Palette::read(
                &{
                    let mut profiles =
                        vec![(camera_label.as_str(), camera_config.bytes.as_slice())];
                    if let Some(bytes) = &map_misc {
                        profiles.push((map_sources.map_label.as_str(), bytes.as_slice()));
                    }
                    profiles
                },
                8 << 20,
            )?,
        }),
        ai_source: Some(crate::campaign_ai::SourceNames::selected(image)?),
        spatial_rules: if crate::campaign_host::ai_possible(context, true) {
            let rules = crate::ai_placement::Rules::reviewed_legacy(image, client.clone())?;
            Some(Arc::new(
                crate::spatial_pool::SpatialRules::reviewed_legacy(image, &rules)?,
            ))
        } else {
            None
        },
        targeting_policy: Some(
            crate::campaign_targeting_policy::TargetingPolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        flee_policy: Some(
            crate::campaign_flee_policy::FleePolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        gathering_policy: Some(
            crate::campaign_gathering_policy::GatheringPolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        captain_policy: Some(
            crate::campaign_captain_policy::CaptainPolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?
            .with_assault(crate::campaign_assault_policy::Rules::read(
                image,
                &source.numeric,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 0,
                    sections: 96,
                },
            )),
        ),
        new_heroes_policy: Some(
            crate::campaign_new_heroes_policy::NewHeroesPolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        slow_chopping_policy: Some(
            crate::campaign_slow_chopping_policy::SlowChoppingPolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        campaign_mode_policy: Some(
            crate::campaign_mode_policy::CampaignModePolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        group_timed_life_policy: Some(
            crate::campaign_group_timed_life_policy::GroupTimedLifePolicy::read(
                image,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        item_classes: Some(item_classes),
        item_sales: Some(item_sales),
        item_use: None,
        inventory: None,
        inventory_powerup: None,
        unit_guards: None,
        localization: Some(localization(reader, image, &client)?),
        player_removal_rules: Some(crate::player_removal_rules::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        enumeration: enum_contracts(context)?,
        rules,
        budgets: budgets(shop),
        camera: source.camera,
        sound_environments,
        // Executed-path loaders attached by campaign_startup fill these stores.
        day_night: crate::day_night::Assets::read(
            &[],
            crate::day_night::Budget {
                models: 32,
                model_bytes: 16 << 20,
                total_bytes: 64 << 20,
                path_bytes: 16 << 10,
            },
        )
        .map_err(|e| e.to_string())?,
        label_sounds: labels,
        label_sound_creation: constructors,
        file_sounds: crate::file_sounds::Assets::read(
            &[],
            crate::file_sounds::Budget {
                resources: 256,
                resource_bytes: 64 << 20,
                total_bytes: 128 << 20,
                metadata_bytes: 1 << 20,
            },
        )
        .map_err(|e| e.to_string())?,
        sound_parameters: crate::sound_parameters::Banks::read(&[], sound_budget)
            .map_err(|e| e.to_string())?,
        sound_playback: Some(sound_playback::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        resources: None,
        cheats: Some(crate::cheat_rules::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        dialog_layout: Some(crate::dialog_layout::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        leaderboard_layout: Some(crate::leaderboard_layout::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        message_layout: Some(crate::message_layout::Rules::reviewed_legacy(
            image,
            client.clone(),
        )?),
        clock: StartupClockInput {
            clock: source.clock,
            global_name: "GAME_STATE_TIME_OF_DAY".into(),
            max_globals: 16384,
            expression_depth: 64,
            expression_work: 1 << 20,
        },
        // Recreation elapsed-time origin; this is not a source time-of-day value.
        timer_time: Some(0.0),
        trigger_runtime: None,
        random: Some(RandomInput {
            policy: Arc::new(source.random),
            max_secondary: 256,
        }),
        numeric: Some(source.numeric),
        script_hash: Some(source.script_hash),
        script_strings: Some(source.script_strings),
        destructable_restore: Some(source.destructable_restore),
        experience_handicap: Some(source.experience),
        health_handicap: Some(source.health),
        native_sight: Some(source.sight),
        hero_skills: Some(HeroSkillsInput {
            rules: source.hero,
            abilities,
            holy_light_art: Some(holy_light_art),
            budget: crate::playercolor_host::HeroBudget {
                abilities_per_unit: 128,
                overlay_objects: 4096,
                modifications_per_ability: 4096,
            },
        }),
        terrain_pathing: Some(
            crate::terrain_pathing::TerrainPathing::read_legacy(
                image,
                client,
                crate::neutral_player::RuleInputBudget {
                    image_bytes: 32 << 20,
                    profile_bytes: 64 << 10,
                    sections: 96,
                },
            )
            .map_err(|e| e.to_string())?,
        ),
        catalog: Arc::clone(&map_sources.catalog),
        defend: DefendSelection {
            tables: Arc::new(tables),
            alias: defend,
        },
        current_research: None,
        // Authored controller roles alone do not establish these runtime inputs.
        post_config: PostConfigObservations::default(),
    })
}

fn localization(
    reader: &Resolver,
    image: &[u8],
    client: &AssetIdentity,
) -> Result<crate::script_localization::Bank, String> {
    use crate::script_localization::{Bank, Budget, Rules};
    use crate::scripts::ScriptAsset;
    let strings = reader
        .resolve_bounded("UI/FrameDef/GlobalStrings.fdf", 4 << 20)
        .map_err(|error| error.to_string())?;
    let hotkeys = reader
        .resolve_bounded("UI/MiscUI.txt", 4 << 20)
        .map_err(|error| error.to_string())?;
    let (strings_label, strings_origin) =
        campaign_assets::identity(&strings, &client.edition, 16 << 10)?;
    let (hotkeys_label, hotkeys_origin) =
        campaign_assets::identity(&hotkeys, &client.edition, 16 << 10)?;
    Bank::read(
        ScriptAsset {
            label: &strings_label,
            bytes: &strings.bytes,
        },
        strings_origin,
        ScriptAsset {
            label: &hotkeys_label,
            bytes: &hotkeys.bytes,
        },
        hotkeys_origin,
        Rules::reviewed_legacy(image, client.clone())?,
        Budget {
            bytes: 8 << 20,
            entries: 65536,
            string_bytes: 1 << 20,
        },
    )
}

fn enum_contracts(context: &ParsedMapContext) -> Result<EnumContracts, String> {
    use pcx_script::ast::Expr;
    let program = context.scripts.program();
    let mut names = std::collections::BTreeSet::new();
    // Select the conversion calls authored in the common constant declarations;
    // checked_selected still validates source, signature, ancestry and domains.
    for global in program.globals() {
        let Some(Expr::Call { callee, .. }) = &global.init else {
            continue;
        };
        let Expr::Ident(name, _) = callee.as_ref() else {
            continue;
        };
        let Some(native) = program.natives().get(name.as_str()) else {
            continue;
        };
        if global.is_constant
            && !global.array
            && name.as_str().starts_with("Convert")
            && global.source == native.source
            && global.ty.kind == native.ret.kind
        {
            names.insert(name.as_str().to_owned());
        }
    }
    if names.is_empty() {
        return Err("selected common source has no constant conversion contracts".into());
    }
    Ok(EnumContracts {
        context: format!("campaign source {:?}", context.sources.common),
        names: names.into_iter().collect(),
        limits: crate::playercolor_host::Limits {
            max_handles: 100000,
            admission_steps: 1 << 20,
            expression_depth: 64,
            expression_work: 4 << 20,
        },
    })
}

/// Inventory qualification needs no map extraction and preserves the selected layer winner.
fn cached_unit_source_maps(
    reader: &Resolver,
    map_label: &str,
    map_source: &str,
) -> Result<Vec<pcx_assets::AssetPath>, String> {
    // Display labels and external maps need not name a mounted map member.
    let source = [map_label, map_source].into_iter().find_map(|candidate| {
        let path = pcx_assets::AssetPath::new(candidate).ok()?;
        if !(path.as_str().ends_with(".w3m") || path.as_str().ends_with(".w3x")) {
            return None;
        }
        reader.source_for(path.as_str()).ok()
    });
    let Some(source) = source else {
        return Ok(Vec::new());
    };
    let mut maps = Vec::new();
    for (index, path) in reader.paths().enumerate() {
        if index >= crate::install_source::MAX_LISTED_PATHS {
            return Err("cached unit source-map inventory exceeds path budget".into());
        }
        if !(path.as_str().ends_with(".w3m") || path.as_str().ends_with(".w3x")) {
            continue;
        }
        if reader
            .source_for(path.as_str())
            .map_err(|e| e.to_string())?
            == source
        {
            maps.try_reserve(1)
                .map_err(|_| "cached unit source-map allocation failed")?;
            maps.push(path.clone());
        }
    }
    Ok(maps)
}

#[cfg_attr(
    feature = "profile-cpu",
    tracing::instrument(skip_all, target = "pcx_cpu", name = "startup.object_sources")
)]
fn defaults(reader: &Resolver, origin: &AssetIdentity) -> Result<DefaultTables, String> {
    let mut tables = Vec::new();
    let mut profiles = Vec::new();
    let mut remaining = 64usize << 20;
    for id in SlkId::ALL {
        let asset = reader
            .resolve_bounded(id.path(), remaining.min(4 << 20) as u64)
            .map_err(|e| e.to_string())?;
        remaining = remaining
            .checked_sub(asset.bytes.len())
            .ok_or("stock table byte budget exceeded")?;
        tables.push((id.path().to_owned(), asset));
    }
    for (visited, path) in reader.paths().enumerate() {
        if visited >= 100000 {
            return Err("stock profile inventory work budget exceeded".into());
        }
        let Some(leaf) = path.as_str().strip_prefix("units/") else {
            continue;
        };
        if leaf.contains('/')
            || ![
                "unitfunc.txt",
                "unitstrings.txt",
                "abilityfunc.txt",
                "abilitystrings.txt",
                "upgradefunc.txt",
                "upgradestrings.txt",
                "itemfunc.txt",
                "itemstrings.txt",
            ]
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
        {
            continue;
        }
        if profiles.len() >= 256 {
            return Err("stock profile count budget exceeded".into());
        }
        let asset = reader
            .resolve_bounded(path.as_str(), remaining.min(4 << 20) as u64)
            .map_err(|e| e.to_string())?;
        remaining = remaining
            .checked_sub(asset.bytes.len())
            .ok_or("stock profile byte budget exceeded")?;
        profiles.push((path.as_str().to_owned(), asset));
    }
    let tables = tables
        .iter()
        .map(|(n, a)| (n.as_str(), a.bytes.as_slice()))
        .collect::<Vec<_>>();
    let profiles = profiles
        .iter()
        .map(|(n, a)| (n.as_str(), a.bytes.as_slice()))
        .collect::<Vec<_>>();
    DefaultTables::from_bytes(
        Identity {
            install: origin.source.clone(),
            edition_version: format!("{}; {}", origin.edition, origin.version),
        },
        &tables,
        &profiles,
        EditorReadLimits {
            max_listed_paths: 512,
            max_asset_bytes: 4 << 20,
            max_aggregate_input_bytes: 128 << 20,
        },
    )
    .map_err(|e| e.to_string())
}

fn defend_alias(tables: &DefaultTables) -> Result<String, String> {
    let mut matches = Vec::new();
    for alias in tables.rawcodes(Family::Ability) {
        let object = tables
            .object(Family::Ability, alias)
            .map_err(|e| e.to_string())?;
        let on = object.profile("Order");
        let off = object.profile("Unorder");
        if matches!(on.as_slice(),[c] if c.parse_error.is_none() && c.text=="defend")
            && matches!(off.as_slice(),[c] if c.parse_error.is_none() && c.text=="undefend")
        {
            matches.push(alias.to_owned());
        }
    }
    match matches.as_slice() {
        [alias] => Ok(alias.clone()),
        _ => Err("selected sources must identify exactly one supported Defend order pair".into()),
    }
}

fn budgets(shop: crate::playercolor_host::ShopCapacity) -> MapStartupBudgets {
    use crate::playercolor_host::*;
    MapStartupBudgets {
        inventory: None,
        player_removal: Some(PlayerRemovalBudget {
            max_players: 10000,
            max_event_deliveries: 65536,
        }),
        groups: 10000,
        map_config: MapConfigBudget {
            text_bytes: 1 << 20,
            start_locations: 10000,
        },
        players: PlayerBudget {
            max_slots: 10000,
            name_bytes: 1 << 20,
        },
        filters: FilterBudget { max_records: 4096 },
        conditions: Some(ConditionBudget { max_records: 4096 }),
        forces: ForceBudget {
            max_records: 4096,
            max_memberships: 65536,
        },
        state_requests: PlayerStateRequestBudget { max_records: 4096 },
        alliances: PlayerAllianceBudget { max_records: 65536 },
        start_priorities: 65536,
        sound_starts: 4096,
        map_music_bytes: 16 << 10,
        file_sound_eax_bytes: 16 << 10,
        stacked_sounds: 4096,
        camera_setup_fields: 4096,
        tech_limits: TechLimitBudget { max_records: 65536 },
        tech_researched: TechLimitBudget { max_records: 65536 },
        ability_availability: 65536,
        destructables: DestructableBudget { max_records: 10000 },
        units: UnitBudget {
            max_records: 10000,
            max_retained_fields: 4096,
            max_modifications: 4096,
        },
        unit_states: UnitStateBudget { max_records: 65536 },
        triggers: TriggerBudget {
            max_triggers: 10000,
            max_unit_events: 65536,
            max_actions: 65536,
        },
        trigger_conditions: Some(65536),
        player_unit_events: Some(65536),
        death_events: Some(65536),
        unit_in_range: None,
        player_events: Some(65536),
        player_chat_events: Some(65536),
        regions: Some(RegionBudget {
            max_regions: 10000,
            max_rect_additions: 65536,
            max_events: 65536,
        }),
        timer_events: 65536,
        game_state_events: 65536,
        player_state_events: 65536,
        unit_state_events: Some(65536),
        stock: Some(StockBudget {
            max_records: 65536,
            shop,
        }),
        leaderboards: Some(LeaderboardBudget {
            max_boards: 4096,
            max_items: 16384,
            max_assignments: 10000,
            text_bytes: 4 << 20,
        }),
        dialogs: Some(DialogBudget {
            max_dialogs: 4096,
            max_buttons: 16384,
            text_bytes: 4 << 20,
            max_events: 65536,
            max_quit_requests: 4096,
        }),
        quests: Some(QuestBudget {
            max_quests: 4096,
            max_items: 16384,
            text_bytes: 4 << 20,
            max_events: 65536,
        }),
        items: Some(ItemBudget {
            max_records: 10000,
            max_retained_fields: 4096,
            max_modifications: 4096,
        }),
        game_exit: 65536,
    }
}

/// The Holy Light `Targetart` model, read by the same binary-model path rule that the
/// day/night models use.
fn holy_light_art(
    reader: &Resolver,
    tables: &DefaultTables,
    abilities: &pcx_objects::editor::Overlay,
) -> Result<Vec<u8>, String> {
    let cells = crate::ability_profile::profiles(tables, abilities, HOLY_LIGHT_ROW, "Targetart")?;
    let [model] = cells.as_slice() else {
        return Err("Holy Light needs exactly one Targetart".into());
    };
    let member = pcx_mdl::binary_model_path(model.trim());
    let asset = reader
        .resolve_bounded(&member, 8 << 20)
        .map_err(|e| e.to_string())?;
    Ok(asset.bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn cached_source_maps_follow_the_selected_archive_winner_without_reading_maps() {
        use pcx_assets::{ArchiveLayer, ContentSource, GameMode, LayerKind, Resolver, SourceInfo};
        struct Source(SourceInfo, Vec<String>);
        impl ContentSource for Source {
            fn info(&self) -> &SourceInfo {
                &self.0
            }
            fn paths(&self) -> Result<Vec<String>, pcx_assets::SourceError> {
                Ok(self.1.clone())
            }
            fn read(
                &self,
                _: &str,
            ) -> Result<Option<pcx_assets::SourceContent>, pcx_assets::SourceError> {
                panic!("source-map qualification must not extract maps")
            }
        }
        let layer = |priority, id: &str, maps: &[&str]| ArchiveLayer {
            priority,
            source: Box::new(Source(
                SourceInfo {
                    id: id.into(),
                    kind: LayerKind::Mpq,
                    origin: format!("{id}.mpq"),
                    version: Some(format!("synthetic generation {id}")),
                },
                maps.iter().map(|s| (*s).into()).collect(),
            )),
        };
        let reader = Resolver::new(
            GameMode::default(),
            None,
            vec![
                layer(
                    1,
                    "selected",
                    &["Maps\\A.w3m", "Maps\\B.w3m", "Maps\\C.w3x", "UI/art.blp"],
                ),
                layer(2, "foreign", &["Maps\\C.w3x", "Maps\\D.w3m"]),
            ],
        )
        .unwrap();
        let maps =
            super::cached_unit_source_maps(&reader, "Maps\\B.w3m", "archive-origin.mpq").unwrap();
        assert_eq!(
            maps.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
            ["maps/a.w3m", "maps/b.w3m"]
        );
        assert_eq!(
            super::cached_unit_source_maps(&reader, "Localized Chapter Title", "Maps\\B.w3m")
                .unwrap(),
            maps,
        );
        for source in [
            "Maps\\missing.w3m",
            "Maps\\..\\B.w3m",
            "UI/art.blp",
            "/external/map.w3x",
        ] {
            assert!(
                super::cached_unit_source_maps(&reader, "Localized Chapter Title", source)
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            super::cached_unit_source_maps(&reader, "Maps\\missing.w3m", "archive-origin.mpq")
                .unwrap()
                .is_empty()
        );
        assert!(
            super::cached_unit_source_maps(&reader, "/external/map.w3x", "archive-origin.mpq")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn conversion_names_come_from_selected_constants_and_refuse_ambiguity() {
        let common = |extra: &str| {
            pcx_script::parse_script(&format!("type gamespeed extends handle\ntype gameevent extends handle\nconstant native ConvertGameSpeed takes integer n returns gamespeed\nconstant native ConvertGameEvent takes integer n returns gameevent\nglobals\nconstant gamespeed Authored = ConvertGameSpeed(7)\nconstant gameevent AuthoredTimer = ConvertGameEvent(19)\n{extra}\nendglobals\n")).unwrap()
        };
        let empty = pcx_script::parse_script("").unwrap();
        let selected = common("");
        let program = pcx_script::resolve_with(
            &empty,
            &[pcx_script::Prelude::new("selected common", &selected)],
        )
        .unwrap();
        assert_eq!(
            super::conversion_global(&program, "ConvertGameSpeed", 7).unwrap(),
            "Authored"
        );
        assert_eq!(
            super::conversion_global(&program, "ConvertGameEvent", 19).unwrap(),
            "AuthoredTimer"
        );
        assert!(super::conversion_global(&program, "ConvertGameSpeed", 2).is_err());
        let duplicate = common("constant gamespeed Alias = ConvertGameSpeed(7)");
        let program = pcx_script::resolve_with(
            &empty,
            &[pcx_script::Prelude::new("selected common", &duplicate)],
        )
        .unwrap();
        assert!(super::conversion_global(&program, "ConvertGameSpeed", 7).is_err());
        let duplicate = common("constant gameevent AnotherTimer = ConvertGameEvent(19)");
        let program = pcx_script::resolve_with(
            &empty,
            &[pcx_script::Prelude::new("selected common", &duplicate)],
        )
        .unwrap();
        assert!(super::conversion_global(&program, "ConvertGameEvent", 19).is_err());
    }

    #[test]
    fn difficulty_selection_follows_source_ordinal_and_name_instead_of_normal() {
        let source = pcx_script::parse_script("type gamedifficulty extends handle\nconstant native ConvertGameDifficulty takes integer n returns gamedifficulty\nglobals\nconstant gamedifficulty MAP_DIFFICULTY_NORMAL = ConvertGameDifficulty(2)\nconstant gamedifficulty AuthoredChoice = ConvertGameDifficulty(37)\nendglobals\n").unwrap();
        let empty = pcx_script::parse_script("").unwrap();
        let program = pcx_script::resolve_with(
            &empty,
            &[pcx_script::Prelude::new("selected common", &source)],
        )
        .unwrap();
        assert_eq!(
            super::conversion_global(&program, "ConvertGameDifficulty", 37).unwrap(),
            "AuthoredChoice"
        );
        assert_eq!(
            super::conversion_global(&program, "ConvertGameDifficulty", 2).unwrap(),
            "MAP_DIFFICULTY_NORMAL"
        );
        assert!(super::conversion_global(&program, "ConvertGameDifficulty", 1).is_err());
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires PCX_CAMPAIGN_INSTALL, PCX_CAMPAIGN_IMAGE, PCX_CAMPAIGN_COMMON and PCX_UPGRADE_QUALIFICATION_DIR"]
fn local_original_upgrade_catalog_and_policy_match_the_roc_runtime_witness() {
    use crate::{
        campaign_data_set::{CampaignRecipe, ImageRules},
        neutral_player::RuleInputBudget,
    };
    use pcx_sim::world::ObjectCatalog;
    use std::path::PathBuf;
    fn bounded(path: impl AsRef<std::path::Path>, limit: u64) -> Vec<u8> {
        use std::io::Read;
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .unwrap()
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(
            bytes.len() as u64 <= limit,
            "local upgrade input exceeds budget"
        );
        bytes
    }
    let required = |key| std::env::var(key).expect(key);
    let install = PathBuf::from(required("PCX_CAMPAIGN_INSTALL"));
    let image_path = required("PCX_CAMPAIGN_IMAGE");
    let image = bounded(&image_path, 32 << 20);
    let common = bounded(required("PCX_CAMPAIGN_COMMON"), 4 << 20);
    let witness = PathBuf::from(required("PCX_UPGRADE_QUALIFICATION_DIR"));
    let json = |name| -> serde_json::Value {
        serde_json::from_slice(&bounded(witness.join(name), 512 << 10)).unwrap()
    };
    let manifest = json("manifest.json");
    let receipt = json("runtime-status.json");
    assert_eq!(receipt["complete"], true);
    assert_eq!(receipt["isolation_verified"], true);
    assert_eq!(receipt["stopped_verified"], true);
    let raw = bounded(receipt["trace"].as_str().unwrap(), 4 << 20);
    assert!(raw.len() <= 4 << 20);
    let trace_hex: String = crate::neutral_player::sha256(&raw)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(receipt["trace_sha256"], trace_hex);
    let prefix = format!(
        "PCX_UPGRADEQ {} stock ",
        manifest["nonce"].as_str().unwrap()
    );
    let rows: Vec<serde_json::Value> = std::str::from_utf8(&raw)
        .unwrap()
        .lines()
        .filter(|line| line.contains("call Preload("))
        .map(|line| {
            let line = line
                .trim()
                .strip_prefix("call Preload( \"")
                .unwrap()
                .strip_suffix("\" )")
                .unwrap()
                .strip_prefix(&prefix)
                .unwrap();
            let mut tokens = line.split_whitespace();
            let tag = tokens.next().unwrap();
            let mut fields = serde_json::Map::new();
            fields.insert("tag".into(), tag.into());
            if tag == "action" {
                assert_eq!(tokens.next(), Some("cancel"));
            }
            for token in tokens {
                let (key, value) = token.split_once('=').unwrap();
                assert!(fields.insert(key.into(), value.into()).is_none());
            }
            serde_json::Value::Object(fields)
        })
        .collect();
    assert_eq!(Some(rows.len() as u64), receipt["records"].as_u64());
    assert_eq!(rows.last().unwrap()["tag"], "end");
    let row = |tag: &str, phase: &str, unit: Option<&str>| {
        rows.iter()
            .find(|r| r["tag"] == tag && r["phase"] == phase && unit.is_none_or(|i| r["i"] == i))
            .unwrap()
    };
    let integer = |value: &serde_json::Value| value.as_str().unwrap().parse::<i32>().unwrap();
    let real = |value: &serde_json::Value| {
        let fields: Vec<_> = value
            .as_str()
            .unwrap()
            .split(':')
            .map(|s| s.parse::<i32>().unwrap())
            .collect();
        let [sign, exponent, mantissa] = fields.as_slice() else {
            panic!("real bit witness")
        };
        if *sign == 0 {
            assert_eq!((*exponent, *mantissa), (0, 0));
            0.
        } else {
            assert!(
                matches!(*sign, -1 | 1)
                    && (-126..=127).contains(exponent)
                    && (1 << 23..1 << 24).contains(mantissa)
            );
            f64::from(*sign) * f64::from(*mantissa) * 2_f64.powi(exponent - 23)
        }
    };
    assert_eq!(rows[0]["expansion"], "0");
    let map_path = manifest["arms"][0]["map"].as_str().unwrap();
    let map_bytes = bounded(map_path, 64 << 20);
    let origin = client_identity(&image, &image_path);
    let image_hex: String = crate::neutral_player::sha256(&image)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(receipt["source_image_sha256"], image_hex);
    let map_hex: String = crate::neutral_player::sha256(&map_bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(manifest["arms"][0]["map_sha256"], map_hex);
    let rules = ImageRules::read(&image, origin.clone()).unwrap();
    let recipe = CampaignRecipe::pin(
        &install,
        pcx_assets::GameMode::default(),
        rules,
        &image,
        Some(&common),
        "VERSION_REIGN_OF_CHAOS",
    )
    .unwrap();
    let reader = recipe
        .open_map(
            &map_bytes,
            map_path,
            pcx_mpq::checked::ReadBudget {
                max_archive_bytes: 64 << 20,
                max_archive_table_bytes: 8 << 20,
                max_raw_packed_bytes: 8 << 20,
                max_decoded_bytes: 8 << 20,
            },
        )
        .unwrap();
    let context = crate::scripts::AssetIdentity {
        source: format!("{}::{}", install.display(), reader.selection.prefix),
        edition: "VERSION_REIGN_OF_CHAOS".into(),
        version: origin.version.clone(),
    };
    let tables = defaults(&reader.resolver, &context).unwrap();
    let overlay = pcx_objects::editor::Overlay::default();
    let catalog = pcx_sim::world::MetadataCatalog {
        editor: tables.editor(),
        units: &overlay,
        items: &overlay,
    };
    let producer = integer(&row("unit", "before-request", Some("0"))["kind"]);
    let target = integer(&row("unit", "upgrade-finish", Some("0"))["kind"]);
    let original = catalog.resolve(producer.to_be_bytes()).unwrap();
    let upgraded = catalog.resolve(target.to_be_bytes()).unwrap();
    let costs = |definition: &pcx_sim::world::Definition| {
        ["goldcost", "lumbercost"]
            .map(|key| crate::player_unit_cost::amount(definition, key).unwrap())
    };
    let misc = reader.resolver.resolve("Units/MiscGame.txt").unwrap();
    let profiles = [(
        misc.provenance.source.origin.as_str(),
        misc.bytes.as_slice(),
    )];
    let budget = RuleInputBudget {
        image_bytes: 32 << 20,
        profile_bytes: 8 << 20,
        sections: 96,
    };
    let training =
        crate::training_rules::Rules::read(&image, context.clone(), &profiles, budget).unwrap();
    let price = training
        .upgrade_costs(Some(costs(&original)), costs(&upgraded))
        .unwrap();
    let before = row("bank", "before-request-0", None);
    let after = row("bank", "after-request-0", None);
    assert_eq!(
        price,
        [
            integer(&before["g0"]) - integer(&after["g0"]),
            integer(&before["w0"]) - integer(&after["w0"])
        ]
    );
    let progression = pcx_objects::editor::hero::Progression::read(&profiles, 8 << 20).unwrap();
    let camera = reader.resolver.resolve("UI/MiscData.txt").unwrap();
    let numeric =
        crate::campaign_client::read(&image, origin, &camera.bytes, context.clone(), progression)
            .unwrap()
            .numeric;
    let spent = row("bank", "after-request-1", None);
    let returned = row("bank", "cancel-immediate", None);
    let refund = price.map(|cost| {
        training
            .refund_for(
                &numeric,
                cost,
                crate::training_rules::RefundKind::StructureUpgrade,
            )
            .unwrap()
    });
    assert_eq!(
        refund,
        [
            integer(&returned["g0"]) - integer(&spent["g0"]),
            integer(&returned["w0"]) - integer(&spent["w0"])
        ]
    );
    for (definition, phase) in [(&original, "before-request"), (&upgraded, "upgrade-finish")] {
        assert_eq!(
            f64::from(crate::player_unit_cost::amount(definition, "HP").unwrap()),
            real(&row("vital", phase, Some("0"))["max"])
        );
    }
    let duration = crate::player_unit_cost::amount(&upgraded, "bldtm").unwrap();
    let pause = real(&row("unit", "resume-immediate", Some("0"))["t"])
        - real(&row("unit", "pause-immediate", Some("0"))["t"]);
    let transition = f64::from(duration) + pause;
    let old = rows
        .iter()
        .rfind(|r| {
            r["tag"] == "unit"
                && r["phase"] == "sample"
                && r["i"] == "0"
                && integer(&r["kind"]) == producer
        })
        .unwrap();
    let new = rows
        .iter()
        .find(|r| {
            r["tag"] == "unit"
                && r["phase"] == "sample"
                && r["i"] == "0"
                && integer(&r["kind"]) == target
        })
        .unwrap();
    assert!(real(&old["t"]) < transition && transition <= real(&new["t"]));
    eprintln!(
        "qualified context={context:?} balance_source={:?} price={price:?} refund={refund:?} duration={duration}",
        tables.assets().get(SlkId::UnitBalance.path())
    );
}

#[cfg(test)]
#[test]
#[ignore = "requires PCX_WAR3_EXE inside the reviewed local Legacy installation"]
fn selected_original_parasite_autocast_production_sources_follow_both_tft_headers() {
    use crate::campaign_data_set::{CampaignRecipe, ImageRules};
    use pcx_sim::world::FieldValue;
    use std::io::Read;
    let image_path = std::path::PathBuf::from(std::env::var_os("PCX_WAR3_EXE").unwrap());
    let mut image = Vec::new();
    std::fs::File::open(&image_path)
        .unwrap()
        .take((32 << 20) + 1)
        .read_to_end(&mut image)
        .unwrap();
    assert!(image.len() <= 32 << 20);
    let origin = client_identity(&image, image_path.to_str().unwrap());
    let recipe = CampaignRecipe::pin(
        image_path.parent().unwrap(),
        pcx_assets::GameMode::default(),
        ImageRules::read(&image, origin.clone()).unwrap(),
        &image,
        None,
        "VERSION_FROZEN_THRONE",
    )
    .unwrap();
    let base = recipe.base_resolver().unwrap();
    let autocast = crate::autocast_rules::Rules::read(&image, origin.clone()).unwrap();
    let orders = crate::campaign_client::order_registry(&image, origin.clone()).unwrap();
    for member in [
        "Maps/FrozenThrone/Campaign/HumanX03Interlude.w3x",
        "Maps/FrozenThrone/Campaign/UndeadX04.w3x",
    ] {
        let map = base.resolve_bounded(member, 64 << 20).unwrap();
        let reader = recipe
            .open_map(
                &map.bytes,
                member,
                pcx_mpq::checked::ReadBudget {
                    max_archive_bytes: 64 << 20,
                    max_archive_table_bytes: 8 << 20,
                    max_raw_packed_bytes: 8 << 20,
                    max_decoded_bytes: 8 << 20,
                },
            )
            .unwrap();
        assert_eq!(reader.selection.prefix, "Custom_V1");
        let tables = defaults(&reader.resolver, &origin).unwrap();
        let overlay = pcx_objects::editor::Overlay::default();
        let catalog = pcx_sim::world::MetadataCatalog {
            editor: tables.editor(),
            units: &overlay,
            items: &overlay,
        };
        let unit = catalog.resolve(*b"nnsw").unwrap();
        let FieldValue::Cell(default) =
            unit.column_field("auto").unwrap().1.value.as_ref().unwrap()
        else {
            panic!("source auto text")
        };
        let FieldValue::Cell(abilities) = unit
            .column_field("abilList")
            .unwrap()
            .1
            .value
            .as_ref()
            .unwrap()
        else {
            panic!("source ability list")
        };
        let ability = abilities
            .split(',')
            .map(str::trim)
            .map(|alias| tables.object(Family::Ability, alias).unwrap())
            .find(|ability| {
                ability.cell(SlkId::AbilityData, "code").unwrap().text == default.as_str()
            })
            .unwrap();
        let source_code = ability.cell(SlkId::AbilityData, "code").unwrap();
        assert!(source_code.parse_error.is_none());
        let class = autocast
            .classes
            .iter()
            .find(|class| class.code.as_slice() == source_code.text.as_bytes())
            .unwrap();
        assert_eq!(class.code, *b"ANpa");
        assert_eq!(ability.rawcode(), "ANpa");
        assert!(class.enable.is_some() && class.tick.is_some());
        for (key, expected) in [
            ("Orderon", Some(class.on)),
            ("Orderoff", Some(class.off)),
            ("Order", None),
        ] {
            let profile = ability.profile(key);
            assert_eq!(profile.len(), 1, "{member}: {key}");
            let cell = &profile[0];
            assert!(cell.parse_error.is_none());
            let order = orders
                .id(cell.text)
                .expect("profile order registered in selected image");
            if let Some(expected) = expected {
                assert_eq!(order, expected);
            } else {
                assert_ne!(order, class.on);
                assert_ne!(order, class.off);
            }
            let selected = reader
                .resolver
                .resolve_bounded(&cell.provenance.asset.member, 4 << 20)
                .unwrap();
            eprintln!(
                "{member} {key}={} profile_source={}",
                cell.text, selected.provenance.locator
            );
        }
        for id in [SlkId::UnitAbilities, SlkId::AbilityData] {
            let asset = reader.resolver.resolve_bounded(id.path(), 4 << 20).unwrap();
            assert!(asset.provenance.locator.contains(&reader.selection.prefix));
            eprintln!(
                "{member} namespace={} {} source={} sha256={:02x?}",
                reader.selection.prefix,
                id.path(),
                asset.provenance.locator,
                crate::neutral_player::sha256(&asset.bytes)
            );
        }
        eprintln!(
            "qualified {member} map_sha256={:02x?} class={:?} activation={:?} image={}",
            crate::neutral_player::sha256(&map.bytes),
            class.code,
            class.enable,
            origin.version
        );
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires PCX_WAR3_EXE, PCX_CAMPAIGN_COMMON and PCX_UPGRADE_MODE_PROBES local inputs"]
fn selected_original_upgrade_modes_use_production_profiles_and_isolate_the_pending_selector() {
    use crate::campaign_data_set::{CampaignRecipe, ImageRules};
    use pcx_sim::world::{FieldValue, ObjectCatalog};
    use std::{
        io::Read,
        path::{Path, PathBuf},
    };
    fn bounded(path: impl AsRef<Path>, limit: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .unwrap()
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        assert!(bytes.len() as u64 <= limit);
        bytes
    }
    let image_path = PathBuf::from(std::env::var_os("PCX_WAR3_EXE").unwrap());
    let image = bounded(&image_path, 32 << 20);
    let common = bounded(std::env::var_os("PCX_CAMPAIGN_COMMON").unwrap(), 4 << 20);
    let root = PathBuf::from(std::env::var_os("PCX_UPGRADE_MODE_PROBES").unwrap());
    let manifest: serde_json::Value =
        serde_json::from_slice(&bounded(root.join("manifest.json"), 64 << 10)).unwrap();
    let hex = |bytes: &[u8]| {
        crate::neutral_player::sha256(bytes)
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>()
    };
    assert_eq!(manifest["source_image_sha256"], hex(&image));
    let origin = client_identity(&image, image_path.to_str().unwrap());
    let rules = ImageRules::read(&image, origin.clone()).unwrap();
    assert_eq!(manifest["flag_mask"], rules.flag_mask);
    let recipe = CampaignRecipe::pin(
        image_path.parent().unwrap(),
        pcx_assets::GameMode::default(),
        rules,
        &image,
        Some(&common),
        "VERSION_REIGN_OF_CHAOS",
    )
    .unwrap();
    let budget = pcx_mpq::checked::ReadBudget {
        max_archive_bytes: 64 << 20,
        max_archive_table_bytes: 8 << 20,
        max_raw_packed_bytes: 4 << 20,
        max_decoded_bytes: 4 << 20,
    };
    let arms = manifest["arms"].as_array().unwrap();
    assert_eq!(arms.len(), 3);
    let mut receipt: Vec<serde_json::Value> = Vec::new();
    for arm in arms {
        let label = arm["map"].as_str().unwrap();
        let bytes = bounded(label, 64 << 20);
        assert_eq!(arm["map_sha256"], hex(&bytes));
        let reader = recipe.open_map(&bytes, label, budget).unwrap();
        let context = AssetIdentity {
            source: format!("{label}::{}", reader.selection.prefix),
            edition: "VERSION_REIGN_OF_CHAOS".into(),
            version: origin.version.clone(),
        };
        let tables = defaults(&reader.resolver, &context).unwrap();
        let overlay = pcx_objects::editor::Overlay::default();
        let catalog = pcx_sim::world::MetadataCatalog {
            editor: tables.editor(),
            units: &overlay,
            items: &overlay,
        };
        let mut units = serde_json::Map::new();
        for code in [*b"htow", *b"hkee"] {
            let definition = catalog.resolve(code).unwrap();
            let mut cells = serde_json::Map::new();
            for key in ["goldcost", "lumbercost", "bldtm", "HP"] {
                cells.insert(
                    key.into(),
                    crate::player_unit_cost::amount(&definition, key)
                        .unwrap()
                        .into(),
                );
            }
            for key in ["manaN", "def", "defType"] {
                let (_, field) = definition.column_field(key).unwrap();
                let Ok(FieldValue::Cell(value)) = &field.value else {
                    panic!("missing source cell {key}")
                };
                cells.insert(key.into(), value.clone().into());
            }
            units.insert(String::from_utf8(code.to_vec()).unwrap(), cells.into());
        }
        let misc = reader
            .resolver
            .resolve_bounded("Units/MiscGame.txt", 4 << 20)
            .unwrap();
        let map = pcx_map::Map::parse(&bytes).unwrap();
        let map_misc = map
            .extract_checked(label, "war3mapMisc.txt", budget)
            .unwrap();
        if let Some(bytes) = &map_misc {
            assert_eq!(arm["arm"], "custom-disabled");
            let disabled = receipt[0]["policy"][0].as_f64().unwrap();
            assert_eq!(
                bytes,
                format!("[Misc]\nUpgradeInProgressIdChange={disabled}\n").as_bytes()
            );
        } else {
            assert_ne!(arm["arm"], "custom-disabled");
        }
        let mut profiles = vec![(
            misc.provenance.source.origin.as_str(),
            misc.bytes.as_slice(),
        )];
        if let Some(bytes) = &map_misc {
            profiles.push((label, bytes));
        }
        let (values, sources) = pcx_objects::editor::misc::misc_scalars(
            &profiles,
            [
                "UpgradeInProgressIdChange",
                "RelativeUpgradeCost",
                "UpgradeRefundRate",
                "UpgradeDamageRefundPenalty",
            ],
            8 << 20,
        )
        .unwrap();
        assert!(values.iter().all(Option::is_some));
        let training = crate::training_rules::Rules::read(
            &image,
            context,
            &profiles,
            crate::neutral_player::RuleInputBudget {
                image_bytes: 32 << 20,
                profile_bytes: 8 << 20,
                sections: 96,
            },
        )
        .unwrap();
        assert_eq!(training.upgrade_policy().is_ok(), values[3] == Some(0.));
        receipt.push(serde_json::json!({"arm":arm["arm"], "map_sha256":hex(&bytes), "selection":reader.selection.prefix, "units":units, "policy":values, "profile_sources":sources, "profile_sha256":hex(&misc.bytes), "map_misc_sha256":map_misc.as_ref().map(|b| hex(b))}));
    }
    assert_eq!(receipt[0]["selection"], "Melee_V0");
    assert_eq!(receipt[1]["selection"], "Custom_V0");
    assert_eq!(receipt[2]["selection"], "Custom_V0");
    assert_eq!(receipt[1]["units"], receipt[2]["units"]);
    assert_eq!(receipt[1]["profile_sha256"], receipt[2]["profile_sha256"]);
    assert_eq!(receipt[1]["policy"][0], 1.);
    assert_eq!(receipt[2]["policy"][0], 0.);
    assert_eq!(
        &receipt[1]["policy"].as_array().unwrap()[1..],
        &receipt[2]["policy"].as_array().unwrap()[1..]
    );
    let output = serde_json::to_vec_pretty(&serde_json::json!({"source_image_sha256":hex(&image), "common_sha256":hex(&common), "arms":receipt})).unwrap();
    assert!(output.len() <= 64 << 10);
    std::fs::write(root.join("source-receipt.tmp"), output).unwrap();
    std::fs::rename(
        root.join("source-receipt.tmp"),
        root.join("source-receipt.json"),
    )
    .unwrap();
}
