#![cfg_attr(all(test, target_arch = "wasm32"), no_main)]
// A browser has no `std::env::args` and no process to exit, so it does not come
// through here: wasm32 boots from `browser::start` instead.
#[cfg(target_arch = "wasm32")]
pub mod browser;
#[cfg(target_arch = "wasm32")]
use peacecraft3::browser_read;
#[cfg(any(test, target_arch = "wasm32"))]
mod import_assets;

#[cfg(not(target_arch = "wasm32"))]
mod background;
mod button_actions;
mod campaign_ack;
mod campaign_actors;
mod campaign_audio;
mod campaign_box_select;
mod campaign_build_ui;
mod campaign_camera_input;
mod campaign_command_card;
mod campaign_cursor;
mod campaign_custom_keys;
mod campaign_diagnostics;
mod campaign_error_view;
mod campaign_escape_menu;
mod campaign_game_input;
mod campaign_ground_lighting;
mod campaign_hud;
mod campaign_in_game_options;
mod campaign_input;
mod campaign_inventory;
mod campaign_leaderboards;
mod campaign_loading_view;
mod campaign_messages;
mod campaign_minimap;
mod campaign_minimap_buttons;
mod campaign_portrait;
mod campaign_prepare;
mod campaign_score_art;
mod campaign_score_model;
mod campaign_score_view;
mod campaign_script_dialogs;
mod campaign_selection;
mod campaign_selection_rules;
mod campaign_training_queue;
mod campaign_uber_splats;
mod campaign_unit_panel;
mod campaign_unit_shadows;
mod campaign_visibility;
mod internal_resolution;
#[cfg(not(target_arch = "wasm32"))]
mod music_wall;
#[cfg(not(target_arch = "wasm32"))]
mod regular_music_epoch;
#[cfg(not(target_arch = "wasm32"))]
mod regular_music_playback;
mod virtual_keys;
use peacecraft3::fdf;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod campaign_audio_probe;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod campaign_human_route;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod campaign_mission_objectives;
mod campaign_workers;
#[cfg(not(target_arch = "wasm32"))]
mod custom_game_screen;
mod glue_menu;
pub mod hud;
pub mod hud_assets;
pub mod hud_render;
mod intro;
mod launch;
mod launch_gui;
mod map_source_controls;
#[cfg(not(target_arch = "wasm32"))]
mod native_campaign;
pub mod rich_text;
pub mod tooltip;
use peacecraft3::map_requests;
mod local_demo;
mod mainmenu;
mod mainmenu_scene;
mod menu_audio;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod menu_colour_gpu_tests;
mod menu_composition;
#[cfg(not(target_arch = "wasm32"))]
mod menu_credits;
mod menu_fade;
mod menu_fog;
mod menu_lighting;
mod menu_material;
mod menu_panel;
mod menu_particle_order;
mod menu_screens;
mod menu_settings;
mod menu_skin;
mod menu_sprites;
mod menu_text;
#[cfg(not(target_arch = "wasm32"))]
mod startup_window;
mod viewer_args;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        // A CLI path for staging and CI; with no arguments the window opens.
        Some("launch") => std::process::exit(launch::main_with(&args[1..])),
        // Explicit model preview with an optional caller-selected terrain tile.
        Some("view") => {
            let request = match viewer_args::ViewerArgs::parse(&args[1..]) {
                Ok(request) => request,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            };
            let install = pcx_gfx::viewer::resolve_install(request.install.as_deref());
            if let Err(e) =
                pcx_gfx::viewer::run_with_terrain(&install, &request.model, request.tile)
            {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        None => {
            launch_gui::app(launch_gui::window_plugin(None), |_| {})
                .add_plugins(pcx_gfx::performance::PerformanceOverlayPlugin)
                .run();
        }
        Some(other) => {
            eprintln!("unknown command {other:?}");
            eprintln!(
                "usage: peacecraft3 [launch <sources|plan|stage> ... | view [INSTALL] MODEL [--tile FOURCC]]"
            );
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/browser_font_contract.rs"]
mod browser_font_contract;

#[cfg(all(test, target_arch = "wasm32"))]
#[path = "../tests/support/map_admission_cases.rs"]
mod admission;
#[cfg(all(test, target_arch = "wasm32"))]
#[path = "../tests/support/map_binding_cases.rs"]
mod binding;
#[cfg(all(test, target_arch = "wasm32"))]
#[path = "../tests/support/map_fixtures.rs"]
mod fixtures;
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[path = "../tests/support/ground_fixtures.rs"]
mod ground_fixtures;

// Shared startup fixture for the native production-path tests (`test-fixtures`). Only the
// publication helpers are used here, so the rest of the shared file is allowed to be unused.
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[allow(
    dead_code,
    reason = "shared integration fixture; the binary uses only publication helpers"
)]
#[path = "../tests/support/map_binding_cases.rs"]
mod binding;
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[allow(
    dead_code,
    reason = "shared integration fixture; the binary uses only publication helpers"
)]
#[path = "../tests/support/campaign_startup_cases.rs"]
mod campaign_startup_cases;
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[allow(
    dead_code,
    reason = "shared integration fixture; the binary uses only publication helpers"
)]
#[path = "../tests/support/map_fixtures.rs"]
mod fixtures;
#[cfg(all(test, any(target_arch = "wasm32", feature = "test-fixtures")))]
use crate::map_source_controls as source_controls;
#[cfg(all(test, target_arch = "wasm32"))]
#[path = "../tests/support/browser_application_gate.rs"]
mod browser_application_gate;

#[cfg(test)]
mod view_format_guard_tests {
    use bevy::render::render_resource::TextureFormat;
    include!("../../../vendor/bevy_render/src/view/texture_view_formats.rs");
}

#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
mod campaign_entry_gpu_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod counting_allocator;
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
mod frametime_bench_tests;
#[cfg(all(test, not(target_arch = "wasm32"), feature = "test-fixtures"))]
#[allow(dead_code, reason = "test-only fixture; binary links only its tests")]
mod gameplay_fixture;
