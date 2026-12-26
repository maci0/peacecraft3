//! Fail-closed execution probe for local extracted common.j/Blizzard.j/war3map.j
//! and live per-tick campaign trace exporter (`trace-map`).
/// Bound on one script or map input; shipped scripts and maps are well below it.
#[cfg(not(target_arch = "wasm32"))]
const MAX_SCRIPT_BYTES: u64 = 64 << 20;

#[cfg(not(target_arch = "wasm32"))]
const HARD_MAX_TRACE_TICKS: u64 = 100_000;

#[cfg(not(target_arch = "wasm32"))]
const LEGACY_STEP_MICROS: u64 = 15_625;

#[cfg(not(target_arch = "wasm32"))]
const MAX_DELTA_EVENTS_PER_TICK: usize = 512;

#[cfg(not(target_arch = "wasm32"))]
fn read_bounded(path: &str) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_SCRIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(format!("input exceeds the {MAX_SCRIPT_BYTES} byte limit"));
    }
    Ok(bytes)
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use pcx_play::scripts::{AssetIdentity, MapScripts, ScriptAsset};
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help"))
    {
        println!(
            "usage: playrun-script <edition> <version> <asset-source> <common.j> <Blizzard.j> <war3map.j> [war3map.wts]\n       playrun-script trace-map --install <dir> --map <path|mpq:member> --addon roc|tft --seed <i32> --ticks <N> [--step-mode legacy|counter] [--step-us <us>] [--sample-every <K>] [--escape-at <tick>] [--output <file.json>] [--preload-out <dir>]"
        );
        return std::process::ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|a| a == "trace-map") {
        return run_trace_map(&args[1..]);
    }
    if !(args.len() == 6 || args.len() == 7) {
        eprintln!(
            "usage: playrun-script <edition> <version> <asset-source> <common.j> <Blizzard.j> <war3map.j> [war3map.wts]"
        );
        return std::process::ExitCode::from(2);
    }
    let result = (|| -> Result<(), String> {
        let mut bytes = Vec::new();
        for path in &args[3..] {
            bytes.push(read_bounded(path).map_err(|e| format!("{path}: {e}"))?);
        }
        let asset = |i: usize| ScriptAsset {
            label: args[i + 3].as_str(),
            bytes: bytes[i].as_slice(),
        };
        let scripts = MapScripts::compile(
            AssetIdentity {
                edition: args[0].clone(),
                version: args[1].clone(),
                source: args[2].clone(),
            },
            asset(0),
            asset(1),
            asset(2),
            (bytes.len() == 4).then(|| asset(3)),
        )?;
        println!(
            "resolved edition={:?} version={:?} source={:?} functions={} natives={}",
            scripts.identity.edition,
            scripts.identity.version,
            scripts.identity.source,
            scripts.program().functions().len(),
            scripts.program().natives().len()
        );
        for digest in &scripts.digests {
            println!("input {:?} fnv1a64={:016x}", digest.label, digest.hash);
        }
        scripts.probe()?;
        println!("config/main executed; campaign outcomes were not evaluated");
        Ok(())
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("playrun-script: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepMode {
    Legacy,
    Counter,
}

#[cfg(not(target_arch = "wasm32"))]
impl StepMode {
    fn as_str(self) -> &'static str {
        match self {
            StepMode::Legacy => "legacy",
            StepMode::Counter => "counter",
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct TraceMapConfig {
    install: std::path::PathBuf,
    map: String,
    addon: pcx_assets::Addon,
    addon_label: &'static str,
    seed: i32,
    ticks: u64,
    step_mode: StepMode,
    step_us: u64,
    sample_every: u64,
    escape_at: Option<u64>,
    output: Option<std::path::PathBuf>,
    preload_out: Option<std::path::PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_trace_map_args(args: &[String]) -> Result<TraceMapConfig, String> {
    const USAGE: &str = "usage: playrun-script trace-map --install <dir> --map <path|mpq:member> --addon roc|tft --seed <i32> --ticks <N> [--step-mode legacy|counter] [--step-us <us>] [--sample-every <K>] [--escape-at <tick>] [--output <file.json>] [--preload-out <dir>]";
    let mut install: Option<String> = None;
    let mut map: Option<String> = None;
    let mut addon: Option<(pcx_assets::Addon, &'static str)> = None;
    let mut seed: Option<i32> = None;
    let mut ticks: Option<u64> = None;
    let mut step_mode = StepMode::Legacy;
    let mut step_us: Option<u64> = None;
    let mut sample_every: u64 = 1;
    let mut escape_at: Option<u64> = None;
    let mut output: Option<std::path::PathBuf> = None;
    let mut preload_out: Option<std::path::PathBuf> = None;

    let mut i = 0usize;
    while i < args.len() {
        let flag = args[i].as_str();
        let (name, value, next_i) = if let Some((k, v)) = flag.split_once('=') {
            (k, v, i + 1)
        } else {
            let v = args
                .get(i + 1)
                .ok_or_else(|| format!("missing value for {flag}\n{USAGE}"))?;
            (flag, v.as_str(), i + 2)
        };
        match name {
            "--install" => install = Some(value.to_string()),
            "--map" => map = Some(value.to_string()),
            "--addon" => {
                addon = Some(match value {
                    "roc" => (pcx_assets::Addon::NoAddon, "roc"),
                    "tft" => (pcx_assets::Addon::Tft, "tft"),
                    _ => return Err(format!("invalid --addon {value:?} (expected roc or tft)")),
                });
            }
            "--seed" => {
                seed = Some(
                    value
                        .parse::<i32>()
                        .map_err(|_| format!("invalid --seed {value:?} (expected signed i32)"))?,
                );
            }
            "--ticks" => {
                let n = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --ticks {value:?}"))?;
                if n > HARD_MAX_TRACE_TICKS {
                    return Err(format!(
                        "--ticks {n} exceeds hard bound {HARD_MAX_TRACE_TICKS}"
                    ));
                }
                ticks = Some(n);
            }
            "--step-mode" => {
                step_mode = match value {
                    "legacy" => StepMode::Legacy,
                    "counter" => StepMode::Counter,
                    _ => {
                        return Err(format!(
                            "invalid --step-mode {value:?} (expected legacy or counter)"
                        ));
                    }
                };
            }
            "--step-us" => {
                let us = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --step-us {value:?}"))?;
                if us == 0 || us > 1_000_000 {
                    return Err(format!("--step-us must be in 1..=1000000 (got {us})"));
                }
                step_us = Some(us);
            }
            "--sample-every" => {
                let k = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --sample-every {value:?}"))?;
                if k == 0 || k > HARD_MAX_TRACE_TICKS {
                    return Err(format!(
                        "--sample-every must be in 1..={HARD_MAX_TRACE_TICKS} (got {k})"
                    ));
                }
                sample_every = k;
            }
            "--escape-at" => {
                let t = value
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --escape-at {value:?}"))?;
                escape_at = Some(t);
            }
            "--output" => output = Some(std::path::PathBuf::from(value)),
            "--preload-out" => preload_out = Some(std::path::PathBuf::from(value)),
            _ => return Err(format!("unknown option {name:?}\n{USAGE}")),
        }
        i = next_i;
    }

    let install =
        std::path::PathBuf::from(install.ok_or_else(|| format!("missing --install\n{USAGE}"))?);
    let map = map.ok_or_else(|| format!("missing --map\n{USAGE}"))?;
    let (addon, addon_label) = addon.ok_or_else(|| format!("missing --addon\n{USAGE}"))?;
    let seed = seed.ok_or_else(|| format!("missing --seed\n{USAGE}"))?;
    let ticks = ticks.ok_or_else(|| format!("missing --ticks\n{USAGE}"))?;
    let resolved_step_us = step_us.unwrap_or(LEGACY_STEP_MICROS);
    if step_mode == StepMode::Legacy && resolved_step_us != LEGACY_STEP_MICROS {
        return Err(format!(
            "--step-us {resolved_step_us} is not supported in legacy mode (fixed {LEGACY_STEP_MICROS} us); use --step-mode counter"
        ));
    }
    if let Some(esc) = escape_at
        && esc > ticks
    {
        return Err(format!("--escape-at {esc} exceeds --ticks {ticks}"));
    }

    Ok(TraceMapConfig {
        install,
        map,
        addon,
        addon_label,
        seed,
        ticks,
        step_mode,
        step_us: resolved_step_us,
        sample_every,
        escape_at,
        output,
        preload_out,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn load_map_bytes(
    cfg: &TraceMapConfig,
    mode: pcx_assets::GameMode,
) -> Result<(String, Vec<u8>), String> {
    if let Some(member) = cfg.map.strip_prefix("mpq:") {
        let exe_path = cfg.install.join("Warcraft III.exe");
        let image = read_bounded(&exe_path.display().to_string())
            .map_err(|e| format!("{}: {e}", exe_path.display()))?;
        let rules = pcx_play::campaign_data_set::ImageRules::read(
            &image,
            pcx_play::campaign_inputs::client_identity(&image, &exe_path.display().to_string()),
        )
        .map_err(|e| format!("image rules: {e}"))?;
        let global = match mode.addon {
            pcx_assets::Addon::NoAddon => "VERSION_REIGN_OF_CHAOS",
            pcx_assets::Addon::Tft => "VERSION_FROZEN_THRONE",
        };
        let recipe = pcx_play::campaign_data_set::CampaignRecipe::pin(
            &cfg.install,
            mode,
            rules,
            &image,
            None,
            global,
        )
        .map_err(|e| format!("campaign recipe: {e}"))?;
        let resolver = recipe
            .base_resolver()
            .map_err(|e| format!("base resolver: {e}"))?;
        let asset = resolver
            .resolve_bounded(member, MAX_SCRIPT_BYTES)
            .map_err(|e| format!("mpq:{member}: {e}"))?;
        Ok((member.to_string(), asset.bytes))
    } else {
        let bytes = read_bounded(&cfg.map).map_err(|e| format!("{}: {e}", cfg.map))?;
        Ok((cfg.map.clone(), bytes))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn hex_digest(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn format_rawcode(raw: [u8; 4]) -> String {
    if raw.iter().all(|b| (0x20..0x7f).contains(b)) {
        String::from_utf8_lossy(&raw).into_owned()
    } else {
        format!("0x{:08x}", u32::from_be_bytes(raw))
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn format_call_site(site: &pcx_play::script_random::order::CallSite) -> String {
    use pcx_play::script_random::order::CallSite;
    match site {
        CallSite::RaceResolution { slot } => format!("race_resolution:{slot}"),
        CallSite::Wander { unit } => format!("wander:{unit}"),
        CallSite::ScriptInteger => "script_integer".to_string(),
        CallSite::ScriptReal => "script_real".to_string(),
        CallSite::SecondaryDie { channel } => format!("secondary_die:{channel}"),
        CallSite::SecondaryReal { channel } => format!("secondary_real:{channel}"),
        CallSite::Gameplay { caller } => format!("gameplay:{caller}"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn combat_event_json(event: &pcx_play::playercolor_host::CombatTraceEvent) -> serde_json::Value {
    use pcx_play::playercolor_host::CombatTraceEvent;
    match event {
        CombatTraceEvent::Acquired {
            source,
            target,
            clock,
        } => serde_json::json!({
            "kind": "acquired",
            "source_unit": source.unit.token(),
            "source_rawcode": format_rawcode(source.rawcode),
            "source_player": source.player,
            "target_unit": target.unit.token(),
            "target_rawcode": format_rawcode(target.rawcode),
            "target_player": target.player,
            "clock": clock,
        }),
        CombatTraceEvent::Ordered {
            source,
            target,
            clock,
        } => serde_json::json!({
            "kind": "ordered",
            "source_unit": source.unit.token(),
            "source_rawcode": format_rawcode(source.rawcode),
            "source_player": source.player,
            "target_unit": target.unit.token(),
            "target_rawcode": format_rawcode(target.rawcode),
            "target_player": target.player,
            "clock": clock,
        }),
        CombatTraceEvent::Damage {
            source,
            target,
            damage,
            life_before,
            clock,
        } => serde_json::json!({
            "kind": "damage",
            "source_unit": source.unit.token(),
            "source_rawcode": format_rawcode(source.rawcode),
            "source_player": source.player,
            "target_unit": target.unit.token(),
            "target_rawcode": format_rawcode(target.rawcode),
            "target_player": target.player,
            "damage": damage,
            "life_before": life_before,
            "clock": clock,
        }),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn snapshot_tick(
    tick: u64,
    startup: &mut pcx_play::headless_startup::Startup,
    prev_rng_len: &mut usize,
    prev_combat_len: &mut usize,
) -> serde_json::Value {
    let host = startup.session.host().expect("admitted session");
    let world_snap = host.capture_world_snapshot();
    let objects = host.objects();
    let game_time = objects.timer_game_time();
    let game_time_bits = game_time.map(|t| format!("{:#018x}", t.to_bits()));
    let paused = objects.game_paused();
    let (control_enabled, interface_visible) = match objects.presentation() {
        Some(p) => (p.control_enabled, p.interface_visible),
        None => (None, None),
    };
    let live_timers = objects.live_timers();
    let exit_requests = objects.game_exit_requests().len();

    let rng_primary = objects
        .script_random_state()
        .map(|s| format!("{:#010x}", s.primary_word()));
    let all_calls = objects.script_random_calls().unwrap_or(&[]);
    let new_calls = all_calls.len().saturating_sub(*prev_rng_len);
    let draws_delta: Vec<serde_json::Value> = all_calls
        .iter()
        .enumerate()
        .skip(*prev_rng_len)
        .take(MAX_DELTA_EVENTS_PER_TICK)
        .map(|(index, rec)| {
            serde_json::json!({
                "index": index,
                "site": format_call_site(&rec.site),
                "primary_word": rec.primary_word.map(|w| format!("{w:#010x}")),
                "secondary_word": rec.secondary_word.map(|w| format!("{w:#010x}")),
            })
        })
        .collect();
    let draws_omitted = new_calls.saturating_sub(draws_delta.len());
    *prev_rng_len = all_calls.len();

    let all_combat = objects.combat_trace().map(|c| c.events()).unwrap_or(&[]);
    let new_combat = all_combat.len().saturating_sub(*prev_combat_len);
    let combat_delta: Vec<serde_json::Value> = all_combat
        .iter()
        .skip(*prev_combat_len)
        .take(MAX_DELTA_EVENTS_PER_TICK)
        .map(combat_event_json)
        .collect();
    let combat_omitted = new_combat.saturating_sub(combat_delta.len());
    *prev_combat_len = all_combat.len();

    let mut units: Vec<_> = objects.executed_units().collect();
    units.sort_by_key(|(id, _)| id.token());
    let units_json: Vec<serde_json::Value> = units
        .iter()
        .map(|&(id, u)| {
            let [x, y] = u.position.unwrap_or([u.x, u.y]);
            let owner = objects
                .player_settings(u.owner)
                .map(|p| p.number)
                .unwrap_or(u.executed_owner);
            let order = objects.current_unit_order(id).ok();
            let moving = u.activity.as_ref().is_some_and(|a| a.moving());
            let dest = u.activity.as_ref().and_then(|a| a.destination());
            let (life, max_life, mana, max_mana) = match u.vitals {
                Some(v) => (
                    Some(v.life),
                    Some(v.max_life),
                    Some(v.mana),
                    Some(v.max_mana),
                ),
                None => (None, None, None, None),
            };
            let (dead, combat_target) = match &u.combat {
                Some(c) => (c.dead, c.target.map(|h| h.token())),
                None => (false, None),
            };
            let (hero_level, hero_xp) = match u.abilities.as_ref().and_then(|a| a.hero.as_ref()) {
                Some(h) => (Some(h.level), h.experience.map(|e| e.xp)),
                None => (None, None),
            };
            serde_json::json!({
                "handle": id.token(),
                "rawcode": format_rawcode(u.definition.rawcode),
                "owner": owner,
                "x": x,
                "y": y,
                "x_bits": format!("{:#010x}", x.to_bits()),
                "y_bits": format!("{:#010x}", y.to_bits()),
                "face": u.face,
                "face_bits": format!("{:#010x}", u.face.to_bits()),
                "life": life,
                "max_life": max_life,
                "mana": mana,
                "max_mana": max_mana,
                "order": order,
                "moving": moving,
                "dest": dest,
                "dead": dead,
                "shown": u.shown,
                "paused": u.paused_since.is_some(),
                "invulnerable": u.invulnerable,
                "combat_target": combat_target,
                "hero_level": hero_level,
                "hero_xp": hero_xp,
            })
        })
        .collect();

    let t_str = game_time
        .map(|t| format!("{t:.6}s"))
        .unwrap_or_else(|| "none".to_string());
    let rng_str = rng_primary.as_deref().unwrap_or("none");
    let summary = format!(
        "t={t_str} units={} rng={rng_str}({}) combat=+{} timers={live_timers}",
        units_json.len(),
        all_calls.len(),
        new_combat
    );
    serde_json::json!({
        "tick": tick,
        "summary": summary,
        "state": {
            "game_time": game_time,
            "game_time_bits": game_time_bits,
            "paused": paused,
            "control_enabled": control_enabled,
            "interface_visible": interface_visible,
            "live_timers": live_timers,
            "exit_requests": exit_requests,
            "ground_items": world_snap.ground_items,
            "destructables": world_snap.destructables,
            "rng": {
                "primary_word": rng_primary,
                "draw_count": all_calls.len(),
                "draws_delta": draws_delta,
                "draws_omitted": draws_omitted,
            },
            "combat_events_delta": combat_delta,
            "combat_events_omitted": combat_omitted,
            "unit_count": units_json.len(),
            "units": units_json,
        }
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn write_json_atomically(path: &std::path::Path, text: &str) -> Result<(), String> {
    if path.exists() {
        return Err(format!(
            "output path already exists (refusing overwrite): {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let staging_name = format!(".playrun-script-{}-{name}.tmp", std::process::id());
    let staging = match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(&staging_name),
        None => std::path::PathBuf::from(&staging_name),
    };
    let res = (|| -> std::io::Result<()> {
        std::fs::write(&staging, text.as_bytes())?;
        std::fs::rename(&staging, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    res.map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(not(target_arch = "wasm32"))]
fn run_trace_map(args: &[String]) -> std::process::ExitCode {
    let cfg = match parse_trace_map_args(args) {
        Ok(cfg) => cfg,
        Err(error) => {
            eprintln!("playrun-script: {error}");
            return std::process::ExitCode::from(2);
        }
    };
    if let Some(out) = &cfg.output
        && out.exists()
    {
        eprintln!(
            "playrun-script: output path already exists (refusing overwrite): {}",
            out.display()
        );
        return std::process::ExitCode::from(2);
    }
    if let Some(dir) = &cfg.preload_out
        && dir.exists()
    {
        eprintln!(
            "playrun-script: preload output directory already exists: {}",
            dir.display()
        );
        return std::process::ExitCode::from(2);
    }

    let mode = pcx_assets::GameMode {
        build: pcx_assets::Build::V1_29b,
        addon: cfg.addon,
        assets: pcx_assets::AssetMode::Vanilla,
        behaviour: pcx_assets::Behaviour::Vanilla,
    };
    let (map_label, map_bytes) = match load_map_bytes(&cfg, mode) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("playrun-script: {error}");
            return std::process::ExitCode::from(2);
        }
    };

    let mut frontier: Option<serde_json::Value> = None;
    let mut ticks_json: Vec<serde_json::Value> = Vec::new();
    let mut admission_hex: Option<String> = None;
    let mut catalog_hex: Option<String> = None;
    let mut preload_files: Vec<String> = Vec::new();

    match pcx_play::headless_startup::start(
        &cfg.install,
        mode,
        &map_label,
        &map_bytes,
        cfg.seed,
        None,
    ) {
        Err(error) => {
            frontier = Some(serde_json::json!({
                "tick": null,
                "phase": "startup",
                "error": error.to_string(),
            }));
        }
        Ok(mut startup) => {
            admission_hex = Some(hex_digest(&startup.admission_digest()));
            catalog_hex = Some(hex_digest(&startup.catalog_receipt()));
            startup
                .session
                .host()
                .expect("admitted session")
                .objects_mut()
                .enable_combat_trace(65536);

            let mut counter_ok = true;
            if cfg.step_mode == StepMode::Counter
                && let Err(error) = startup
                    .session
                    .host()
                    .expect("admitted session")
                    .objects_mut()
                    .select_native_counter_platform()
            {
                frontier = Some(serde_json::json!({
                    "tick": 0,
                    "phase": "counter_init",
                    "error": error.to_string(),
                }));
                counter_ok = false;
            }

            let mut prev_rng_len = 0usize;
            let mut prev_combat_len = 0usize;
            ticks_json.push(snapshot_tick(
                0,
                &mut startup,
                &mut prev_rng_len,
                &mut prev_combat_len,
            ));

            if counter_ok {
                let step_dur = std::time::Duration::from_micros(cfg.step_us);
                for tick in 1..=cfg.ticks {
                    if cfg.escape_at == Some(tick)
                        && let Err(error) = startup
                            .session
                            .host()
                            .expect("admitted session")
                            .objects_mut()
                            .fire_local_player_event("EVENT_PLAYER_END_CINEMATIC")
                    {
                        frontier = Some(serde_json::json!({
                            "tick": tick,
                            "phase": "escape",
                            "error": error.to_string(),
                        }));
                        ticks_json.push(snapshot_tick(
                            tick,
                            &mut startup,
                            &mut prev_rng_len,
                            &mut prev_combat_len,
                        ));
                        break;
                    }

                    let step_result = match cfg.step_mode {
                        StepMode::Legacy => {
                            startup.step_clock(1).map(|_| ()).map_err(|e| e.to_string())
                        }
                        StepMode::Counter => startup
                            .session
                            .advance_native_counter_frame(Some(step_dur), 4096)
                            .map(|_| ())
                            .map_err(|e| e.to_string()),
                    };

                    if let Err(error) = step_result {
                        frontier = Some(serde_json::json!({
                            "tick": tick,
                            "phase": "step",
                            "error": error,
                        }));
                        ticks_json.push(snapshot_tick(
                            tick,
                            &mut startup,
                            &mut prev_rng_len,
                            &mut prev_combat_len,
                        ));
                        break;
                    }

                    if tick % cfg.sample_every == 0 || tick == cfg.ticks {
                        ticks_json.push(snapshot_tick(
                            tick,
                            &mut startup,
                            &mut prev_rng_len,
                            &mut prev_combat_len,
                        ));
                    }
                }
            }

            if let Some(preload_dir) = &cfg.preload_out
                && let Some(report) = startup.session.host().and_then(|h| h.preload_report())
                && !report.generated.is_empty()
            {
                if let Err(error) = std::fs::create_dir_all(preload_dir) {
                    eprintln!("playrun-script: {}: {error}", preload_dir.display());
                    return std::process::ExitCode::from(2);
                }
                for (name, content) in &report.generated {
                    let safe_name = name
                        .rsplit(['/', '\\'])
                        .next()
                        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
                        .unwrap_or("preload.txt");
                    let dest = preload_dir.join(safe_name);
                    if let Err(error) = std::fs::write(&dest, content.as_bytes()) {
                        eprintln!("playrun-script: {}: {error}", dest.display());
                        return std::process::ExitCode::from(2);
                    }
                    preload_files.push(dest.display().to_string());
                }
            }
        }
    }

    let doc = serde_json::json!({
        "schema": "campaign-tick-v1",
        "provenance": {
            "tool": "playrun-script trace-map",
            "map_label": map_label,
            "addon": cfg.addon_label,
            "step_mode": cfg.step_mode.as_str(),
            "step_us": cfg.step_us,
            "sample_every": cfg.sample_every,
            "escape_at": cfg.escape_at,
            "admission_digest": admission_hex,
            "catalog_receipt": catalog_hex,
            "preload_generated": preload_files,
        },
        "header": {
            "map": map_label,
            "addon": cfg.addon_label,
            "seed": cfg.seed,
            "step_mode": cfg.step_mode.as_str(),
            "step_us": cfg.step_us,
            "ticks_requested": cfg.ticks,
        },
        "frontier": frontier,
        "ticks": ticks_json,
    });

    let rendered = match serde_json::to_string_pretty(&doc) {
        Ok(s) => format!("{s}\n"),
        Err(error) => {
            eprintln!("playrun-script: json serialization failed: {error}");
            return std::process::ExitCode::from(2);
        }
    };

    if let Some(out_path) = &cfg.output {
        if let Err(error) = write_json_atomically(out_path, &rendered) {
            eprintln!("playrun-script: {error}");
            return std::process::ExitCode::from(2);
        }
        let summary = serde_json::json!({
            "output": out_path.display().to_string(),
            "schema": "campaign-tick-v1",
            "ticks_recorded": ticks_json.len(),
            "frontier": frontier,
            "preload_generated": preload_files,
        });
        println!(
            "{}",
            serde_json::to_string(&summary).expect("summary serializes")
        );
    } else {
        print!("{rendered}");
    }

    if frontier.is_some() {
        std::process::ExitCode::from(1)
    } else {
        std::process::ExitCode::SUCCESS
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
