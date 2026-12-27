//! Reviewed Legacy client bindings for normal campaign preparation.
//! Only instruction locations and image identity are fixed here. All game values
//! and names are decoded by the existing readers from the selected source bytes.
use crate::{
    camera_margins::{CameraMarginBinding, CameraMarginBudget, CameraMargins, SourceWindow},
    hero_skills,
    neutral_player::{RuleInputBudget, sha256},
    neutral_rule_input::Pe,
    player_handicap, script_numeric,
    script_random::profile,
    scripts::AssetIdentity,
    startup_clock,
};
use pcx_objects::editor::hero::Progression;

#[path = "campaign_fresh_settings.rs"]
mod fresh;
pub use fresh::{FreshSettings, FreshTriggers, fresh_settings, fresh_triggers};

pub struct Inputs {
    pub camera: CameraMargins,
    pub numeric: script_numeric::NumericPolicy,
    pub script_hash: crate::playercolor_host::ScriptHashPolicy,
    pub script_strings: crate::playercolor_host::ScriptStringPolicy,
    pub destructable_restore: crate::playercolor_host::RestoreLifePolicy,
    pub random: profile::Policy,
    pub clock: startup_clock::StartupClock,
    pub experience: player_handicap::Rules,
    pub health: player_handicap::HealthRules,
    pub sight: crate::native_sight::Rules,
    pub hero: hero_skills::Rules,
}

const BUDGET: RuleInputBudget = RuleInputBudget {
    image_bytes: 32 << 20,
    profile_bytes: 64 << 10,
    sections: 96,
};

/// The same admitted multiplication role used by numeric and construction readers.
pub fn numeric_multiplication(image: &[u8]) -> Result<SourceWindow, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err("unsupported numeric multiplication client".into());
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let va = 0x99ffe0;
    let len = 195;
    let bytes = pe
        .read_from(va, true)
        .map_err(|e| e.to_string())?
        .get(..len as usize)
        .ok_or("truncated numeric multiplication")?;
    Ok(SourceWindow {
        va,
        len,
        digest: sha256(bytes),
    })
}

/// Source-bound startup RNG consumer policies for the reviewed Legacy 1.29.2.9231 image.
pub fn startup_random(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<crate::script_random::engine_seed::StartupRandomPolicies, String> {
    use crate::script_random::engine_seed::{
        AttackInitScanBinding, AttackInitScanPolicy, EngineSeedBinding, EngineSeedPolicy,
        RaceResolutionBinding, RaceResolutionPolicy, StartupRandomPolicies, WanderDelayBinding,
        WanderDelayPolicy,
    };
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!("{}: unsupported startup RNG client", origin.source));
    }
    let image_sha256 = crate::menu_lighting::REVIEWED_IMAGE;
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let window = |va, len| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, true)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or("truncated startup RNG window")?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    let engine_seed = EngineSeedPolicy::read(
        image,
        EngineSeedBinding {
            origin: origin.clone(),
            image_sha256,
            accumulator_mix: window(0x51c2a9, 21)?,
            seed_branch: window(0x51c924, 53)?,
            secondary_wrapper: window(0x6647c0, 20)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let race_resolution = RaceResolutionPolicy::read(
        image,
        RaceResolutionBinding {
            origin: origin.clone(),
            image_sha256,
            race_resolution: window(0x47ea9e, 119)?,
            player_reset: window(0x4bdf27, 10)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let wander_delay = WanderDelayPolicy::read(
        image,
        WanderDelayBinding {
            origin: origin.clone(),
            image_sha256,
            wander_duration: window(0xbe6fb0, 136)?,
            high_init: window(0x41dca0, 16)?,
            low_init: window(0x41dcb0, 16)?,
            code_getter: window(0xbe6c10, 6)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let attack_init_scan = AttackInitScanPolicy::read(
        image,
        AttackInitScanBinding {
            origin: origin.clone(),
            image_sha256,
            init_scan: window(0xb1928e, 53)?,
            idle_cadence_init: window(0x4166c0, 53)?,
            target_cadence_init: window(0x416700, 16)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let item_policy = choose_random_item(image, origin)?;
    Ok(StartupRandomPolicies {
        engine_seed: std::sync::Arc::new(engine_seed),
        race_resolution: std::sync::Arc::new(race_resolution),
        wander_delay: std::sync::Arc::new(wander_delay),
        attack_init_scan: std::sync::Arc::new(attack_init_scan),
        choose_random_item: std::sync::Arc::new(item_policy),
    })
}

/// Source-bound `ChooseRandomItemEx` secondary-stream die policy for Legacy 1.29.2.9231.
pub fn choose_random_item(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<crate::script_random::engine_seed::ChooseRandomItemPolicy, String> {
    use crate::script_random::engine_seed::{ChooseRandomItemBinding, ChooseRandomItemPolicy};
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!("{}: unsupported item RNG client", origin.source));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let window = |va, len| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, true)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or("truncated item RNG window")?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    ChooseRandomItemPolicy::read(
        image,
        ChooseRandomItemBinding {
            origin,
            image_sha256: crate::menu_lighting::REVIEWED_IMAGE,
            choose_ex_wrapper: window(0x48a7c0, 25)?,
            secondary_die_draw: window(0x6c4b5d, 8)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())
}

pub fn unit_activity(
    image: &[u8],
    origin: AssetIdentity,
    registry: &crate::order_registry::Registry,
) -> Result<crate::unit_activity::Rules, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!("{}: unsupported activity client", origin.source));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let window = |va, len| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, true)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or("truncated activity comparison")?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    crate::unit_activity::Rules::read(
        image,
        crate::unit_activity::Binding {
            origin,
            image_sha256: crate::menu_lighting::REVIEWED_IMAGE,
            hold: window(0xb64316, 5)?,
            stop: window(0x6a16c6, 6)?,
            movement: window(0xb64586, 5)?,
            patrol: window(0xb64594, 5)?,
        },
        registry,
        BUDGET,
    )
}

pub fn order_registry(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<crate::order_registry::Registry, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!(
            "{}: unsupported order-registry client",
            origin.source
        ));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let va = 0xb11550;
    let len = 0xb12c75 - va;
    let code = pe
        .read_from(va, true)
        .map_err(|e| e.to_string())?
        .get(..len as usize)
        .ok_or("truncated order registry")?;
    crate::order_registry::Registry::read(
        image,
        crate::order_registry::Binding {
            origin,
            image_sha256: crate::menu_lighting::REVIEWED_IMAGE,
            initializer: SourceWindow {
                va,
                len,
                digest: sha256(code),
            },
            bootstrap: SourceWindow {
                va: 0x47abbf,
                len: 21,
                digest: sha256(
                    pe.read_from(0x47abbf, true)
                        .map_err(|e| e.to_string())?
                        .get(..21)
                        .ok_or("truncated order bootstrap")?,
                ),
            },
            direct_register: 0x47c4a0,
            register: 0x47c550,
        },
        BUDGET,
        4096,
        1024,
    )
}

pub fn placement_rules(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<crate::unit_placement::Rules, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!("{}: unsupported placement client", origin.source));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let window = |va, len| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, true)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or("truncated placement role")?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    crate::unit_placement::Rules::read(
        image,
        crate::unit_placement::Binding {
            origin,
            image_sha256: crate::menu_lighting::REVIEWED_IMAGE,
            normalization: window(0x8002d1, 5)?,
            initial_position: window(0x8baf2d, 5)?,
            small_radius: window(0x8bc929, 8)?,
            large_radius: window(0x8bc966, 8)?,
            one_initializer: window(0x401460, 16)?,
            two_initializer: window(0x401560, 16)?,
            ground_mask: window(0x67cebc, 5)?,
            fly_mask: window(0x67cec3, 5)?,
            float_mask: window(0x67cece, 5)?,
            amphibious_mask: window(0x67ced5, 5)?,
            terrain_xy: window(0x735a87, 8)?,
            terrain_height: window(0x7361b4, 19)?,
            texture_channels: window(0x4deb57, 48)?,
            texture_build_mask: window(0x690375, 4)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())
}

pub fn string_rules(
    image: &[u8],
    origin: AssetIdentity,
) -> Result<crate::playercolor_host::ScriptStringPolicy, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!(
            "{}: unsupported script-string client",
            origin.source
        ));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| e.to_string())?;
    let image_sha256 = sha256(image);
    let window = |va, len, code| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or("truncated script-string source window")?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    crate::playercolor_host::ScriptStringPolicy::read(
        image,
        crate::playercolor_host::ScriptStringBinding {
            origin,
            image_sha256,
            case: window(0x4ac4c0, 0xd5, true)?,
            copy: window(0x433500, 0x65, true)?,
            upper_jump: window(0x434600, 5, true)?,
            lower_jump: window(0x4339e0, 5, true)?,
            upper: window(0xa780d6, 0x5d, true)?,
            lower: window(0xa77452, 0x5d, true)?,
            substring: window(0x4ac8f0, 0x85, true)?,
            slice: window(0x4699c0, 0x125, true)?,
            entry: window(0xa574bc, 10, true)?,
            startup: window(0xa5732f, 0x19, true)?,
            crt_init: window(0xa569b8, 0x39, true)?,
            callbacks: window(0xa950f8, 0x12, true)?,
            walker: window(0xaa4d3d, 0x83, true)?,
            locale_init: window(0xa94fc7, 0x12, true)?,
            locale_store: window(0xa950c7, 0x2f, true)?,
        },
        BUDGET,
    )
}

pub fn read(
    image: &[u8],
    origin: AssetIdentity,
    camera_config: &[u8],
    camera_origin: AssetIdentity,
    progression: Progression,
) -> Result<Inputs, String> {
    if image.len() > BUDGET.image_bytes || sha256(image) != crate::menu_lighting::REVIEWED_IMAGE {
        return Err(format!(
            "{}: unsupported campaign client; no source rules substituted",
            origin.source
        ));
    }
    let pe = Pe::parse(image, BUDGET).map_err(|e| format!("{}: {e}", origin.source))?;
    let window = |va: u32, len: u32, code: bool| -> Result<SourceWindow, String> {
        let bytes = pe
            .read_from(va, code)
            .map_err(|e| e.to_string())?
            .get(..len as usize)
            .ok_or_else(|| format!("{}: truncated reviewed window {va:#x}", origin.source))?;
        Ok(SourceWindow {
            va,
            len,
            digest: sha256(bytes),
        })
    };
    // The complete-image fingerprint qualifies these reviewed role locations.
    let image_sha256 = crate::menu_lighting::REVIEWED_IMAGE;
    let math_sub = window(0x9a00b0, 264, true)?;
    let math_add = window(0x9a01c0, 262, true)?;
    let math_mul = numeric_multiplication(image)?;
    let math_lzcnt = window(0x9a0330, 29, true)?;
    let math_i32_to_real = window(0x9a1620, 92, true)?;
    let math = crate::script_math::Binding {
        image_sha256,
        square_root_native: window(0x4ac1a0, 94, true)?,
        arctangent2_native: window(0x489fd0, 126, true)?,
        square_root: window(0x9a20a0, 164, true)?,
        integer_root: window(0x9a2150, 61, true)?,
        arctangent2: window(0x9a0cf0, 161, true)?,
        arctangent: window(0x9a0da0, 423, true)?,
        zero_initializer: window(0x401300, 16, true)?,
        one_initializer: window(0x401460, 16, true)?,
        trig: Some(crate::script_math::TrigBinding {
            sine_native: window(0x4ac180, 26, true)?,
            cosine_native: window(0x48afc0, 26, true)?,
            sine: window(0x9a1da0, 288, true)?,
            cosine: window(0x9a0fe0, 289, true)?,
        }),
        pow: Some(crate::script_math::PowBinding {
            pow_native: window(0x4a4360, 170, true)?,
            soft_pow: window(0x9a1be0, 186, true)?,
            int_pow: window(0x9a1ca0, 90, true)?,
            soft_ln: window(0x9a1960, 290, true)?,
            ln_poly: window(0x9a0350, 262, true)?,
            soft_exp: window(0x9a14c0, 96, true)?,
            exp_pos: window(0x9a0460, 385, true)?,
            truncate: window(0x9a07b0, 80, true)?,
            neg_one_initializer: window(0x4017c0, 16, true)?,
        }),
    };
    let formatting = script_numeric::FormatBinding {
        image_sha256,
        r2s: window(0x4a4b10, 104, true)?,
        r2sw: window(0x4a4b80, 106, true)?,
        body: window(0x9a0870, 0x2b0, true)?,
        floor: window(0x9a1520, 152, true)?,
        truncate: window(0x9a07b0, 80, true)?,
        rounding: window(0x10db0a8, 4, false)?,
        large_limit: window(0x10db134, 4, false)?,
        format: window(0xed9f30, 9, false)?,
        integer_format: window(0xe6ddd8, 3, false)?,
    };

    let timer_queries = script_numeric::timer_query::Binding {
        image_sha256,
        segment_initializer: window(0x40d210, 16, true)?,
        zero_initializer: window(0x401300, 16, true)?,
        constructor: window(0x4fe380, 0xd1, true)?,
        start: window(0x7fb820, 0x118, true)?,
        schedule: window(0x7fb940, 0x5c, true)?,
        remainder: window(0x9a1a90, 0x142, true)?,
        remaining: window(0x7fc0b0, 0x104, true)?,
        full_timeout: window(0x7fbad0, 0xbe, true)?,
        active_elapsed: window(0x7fbb90, 0x34, true)?,
        inactive_elapsed: window(0x4fe470, 0x6f, true)?,
        pause: window(0x4fe640, 0x46, true)?,
        resume: window(0x4fe6b0, 0x38, true)?,
        rearm: window(0x4fe5d0, 0x6a, true)?,
        stop: window(0x7fbbd0, 0x3c, true)?,
        dispatch: window(0x4fdf90, 0x4a, true)?,
        expiry_dispatch: window(0x7fc390, 0x16b, true)?,
    };
    let rectangle_clamp = script_numeric::rectangle_clamp::Binding {
        image_sha256,
        point_clamp: window(0x7f4a60, 0x91, true)?,
        inset_initializer: window(0x4015b0, 16, true)?,
        corner_calls: [
            window(0x4a1a53, 18, true)?,
            window(0x4a4d14, 21, true)?,
            window(0x4a1bba, 23, true)?,
            window(0x4a9a27, 21, true)?,
        ],
    };
    let region_cells = script_numeric::region_cells::Binding {
        image_sha256,
        point: window(0x8017a0, 0xc8, true)?,
        rectangle: window(0x801a89, 0xe5, true)?,
        rounding: window(0x801930, 0x7f, true)?,
        floor: formatting.floor,
        truncate: formatting.truncate,
        cell_coordinates: [window(0x65d350, 0x3a, true)?, window(0x65d390, 0x3a, true)?],
        cell_edit: window(0x8019b0, 0x90, true)?,
        cell_rounding: window(0x8018e0, 0x43, true)?,
        cell_calls: [
            window(0x4a4e62, 15, true)?,
            window(0x4a4eb0, 17, true)?,
            window(0x4a4f42, 15, true)?,
            window(0x4a4f90, 17, true)?,
        ],
    };
    let rectangle_motion = script_numeric::rectangle_motion::Binding {
        image_sha256,
        movement: window(0x4a33a0, 0xea, true)?,
        movement_calls: [window(0x4a334b, 5, true)?, window(0x4a3396, 5, true)?],
        center_getters: [window(0x494f40, 0x72, true)?, window(0x494fc0, 0x71, true)?],
        center_factor: window(0x10db0a8, 4, false)?,
    };
    let unit_race_table = script_numeric::unit_race_table::Binding {
        image_sha256,
        mapper: window(0x692890, 83, true)?,
        table: window(0x10dcd80, 96, false)?,
    };
    let numeric = script_numeric::NumericPolicy::read(
        image,
        script_numeric::Binding {
            origin: origin.clone(),
            image_sha256,
            literal: window(0x8df660, 238, true)?,
            division: window(0x9a02d0, 57, true)?,
            reciprocal: window(0x9a1d00, 103, true)?,
            reciprocal_table: window(0xed6cf0, 4100, false)?,
            equality: window(0x8d8d10, 53, true)?,
            equality_constant: window(0x10db054, 4, false)?,
            inequality: window(0x8d7e32, 162, true)?,
            math_sub,
            math_add,
            math_mul,
            math_lzcnt,
            math_i32_to_real,
        },
        BUDGET,
        4096,
    )
    .and_then(|numeric| numeric.with_math(image, &math, BUDGET))
    .and_then(|numeric| numeric.with_formatting(image, &formatting, BUDGET))
    .and_then(|numeric| numeric.with_timer_queries(image, &timer_queries, BUDGET))
    .and_then(|numeric| numeric.with_native_game_clock(image, BUDGET))
    .and_then(|numeric| numeric.with_rectangle_clamp(image, &rectangle_clamp, BUDGET))
    .and_then(|numeric| numeric.with_rectangle_motion(image, &rectangle_motion, BUDGET))
    .and_then(|numeric| numeric.with_region_cells(image, &region_cells, BUDGET))
    .and_then(|numeric| numeric.with_unit_race_table(image, &unit_race_table, BUDGET))
    .map_err(|e| e.to_string())?;
    let script_strings = string_rules(image, origin.clone())?;
    let script_hash = crate::playercolor_host::ScriptHashPolicy::read(
        image,
        crate::playercolor_host::ScriptHashBinding {
            origin: origin.clone(),
            image_sha256,
            handler: window(0x4ac5a0, 33, true)?,
            raw: window(0x469010, 14, true)?,
            normalize: window(0x433890, 127, true)?,
            core: window(0x4347f0, 0x1fb, true)?,
            tails: window(0x4349ec, 44, false)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let destructable_restore = crate::playercolor_host::RestoreLifePolicy::read(
        image,
        crate::playercolor_host::RestoreLifeBinding {
            origin: origin.clone(),
            image_sha256,
            body: window(0x6d2a30, 0x75, true)?,
            zero_initializer: window(0x401300, 16, true)?,
            threshold: window(0x10db054, 4, false)?,
            minimum: window(0x10db0a8, 4, false)?,
            subtract_va: 0x9a00b0,
            convert_va: 0x9a1620,
        },
        BUDGET,
    )?;
    let random = profile::Policy::read(
        image,
        profile::Binding {
            origin: origin.clone(),
            image_sha256,
            seed: window(0x9892a0, 119, true)?,
            draw: window(0x480dd0, 169, true)?,
            integer: window(0x494e40, 60, true)?,
            real: window(0x494e80, 177, true)?,
            set_seed: window(0x4a99a0, 39, true)?,
            secondary: window(0x69a0d0, 251, true)?,
            real_constant_init: window(0x4017c0, 16, true)?,
            math_sub,
            math_add,
            math_mul,
            math_lzcnt,
            math_i32_to_real,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let camera = CameraMargins::read(
        image,
        CameraMarginBinding {
            origin: origin.clone(),
            image_sha256,
            section: window(0xe6eb40, 14, false)?,
            keys: [
                window(0xe6eb38, 5, false)?,
                window(0xe6eb50, 6, false)?,
                window(0xe6eb58, 4, false)?,
                window(0xe6eb5c, 7, false)?,
            ],
            scale: window(0xe78348, 4, false)?,
        },
        camera_config,
        camera_origin,
        CameraMarginBudget {
            image: BUDGET,
            config_bytes: 2 << 20,
        },
    )
    .map_err(|e| e.to_string())?;
    let clock = startup_clock::StartupClock::read(
        image,
        startup_clock::Binding {
            origin: origin.clone(),
            image_sha256,
            initializer: window(0x401300, 16, true)?,
            scale_initializer: window(0x401460, 16, true)?,
        },
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let experience = player_handicap::Rules::read(
        image,
        player_handicap::Binding {
            origin: origin.clone(),
            image_sha256,
            setter: window(0x4a9660, 97, true)?,
            getter: window(0x4945c0, 33, true)?,
            maximum_initializer: window(0x401350, 16, true)?,
            null_initializer: window(0x401460, 16, true)?,
            reset: window(0x4bdf74, 21, true)?,
        },
        &numeric,
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let health = player_handicap::HealthRules::read(
        image,
        player_handicap::HealthBinding {
            origin: origin.clone(),
            image_sha256,
            setter: window(0x4a95a0, 192, true)?,
            getter: window(0x494590, 33, true)?,
            maximum_initializer: window(0x401350, 16, true)?,
            null_initializer: window(0x401460, 16, true)?,
            reset: window(0x4bdf31, 67, true)?,
            rounder: window(0x9a1d70, 40, true)?,
            floor: window(0x9a1520, 232, true)?,
        },
        &numeric,
        BUDGET,
    )
    .map_err(|e| e.to_string())?;
    let hero = hero_skills::Rules::read(
        image,
        hero_skills::Binding {
            origin: origin.clone(),
            image_sha256,
            level_initializer: window(0xb3d7e5, 7, true)?,
            level_query: window(0x691920, 20, true)?,
            points_initializer: window(0xb3f1b8, 21, true)?,
            slot_limit: window(0xb3f135, 5, true)?,
            first_rank: window(0xb3f5b1, 16, true)?,
            hero_comparison: window(0x6d659d, 8, true)?,
            hero_handler: window(0x6d65b8, 11, true)?,
            other_implicit: [
                0x6d6577, 0x6d6581, 0x6d658b, 0x6d6593, 0x6d65a5, 0x6d65c3, 0x6d65cd, 0x6d65d5,
                0x6d65f3,
            ]
            .into_iter()
            .map(|va| window(va, 6, true))
            .collect::<Result<_, _>>()?,
        },
        progression,
        BUDGET,
    )?;
    let sight = crate::native_sight::Rules::reviewed_legacy(image, origin)?;
    Ok(Inputs {
        camera,
        numeric,
        script_hash,
        script_strings,
        destructable_restore,
        random,
        clock,
        experience,
        health,
        sight,
        hero,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity() -> AssetIdentity {
        AssetIdentity {
            source: "synthetic client".into(),
            edition: "fixture".into(),
            version: "fixture".into(),
        }
    }
    #[test]
    fn unsupported_client_cannot_substitute_source_rules() {
        let progression = Progression::read(
            &[(
                "fixture",
                b"[Misc]\nMaxHeroLevel=21\nHeroAbilityLevelSkip=4\n",
            )],
            1024,
        )
        .unwrap();
        let error = read(
            b"MZ unsupported",
            identity(),
            b"[Camera]\n",
            identity(),
            progression,
        )
        .err()
        .expect("unsupported client");
        assert!(error.contains("unsupported campaign client"));
    }
}
