//! GUI launcher.
//!
//! The CLI in [`crate::launch`] stays, because staging assets from CI or a
//! script should not need a window. This is the human front-end: pick a source,
//! pick a game mode, stage, and see what landed.
//!
//! Rendering the launcher on the engine it stages for is deliberate — one fewer
//! dependency, and the launcher and the game share a version.

use crate::menu_composition::{MenuColourCamera, colour as menu_colour};
use crate::menu_material::MenuMaterial;
use bevy::ecs::system::SystemParam;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::widget::ImageNode;

use bevy::ui::InteractionDisabled;
// The 0.20 button: `bevy::ui::Button` is a deprecated alias for a
// crate-private marker that cannot be spawned. `ui_widgets::Button` is its
// replacement; its held-down state is the `Pressed` component, which is what
// `Interaction::Pressed` used to mean here.
use bevy::ui_widgets::Button;

use crate::launch::{Addon, AssetMode, Behaviour, GameMode, classify, stage};

mod ambience;
#[cfg(not(target_arch = "wasm32"))]
mod fast_path;
mod plate;
use plate::{Page, Skin};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use plate::{campaign_heading, chapter_row};

#[derive(Resource)]
pub struct Launcher {
    source: String,
    mode: GameMode,
    log: Vec<String>,
    staging: bool,
    /// Local browser demo restrictions; `None` leaves native/dev mode unchanged.
    content_editions: Option<crate::local_demo::MenuEditions>,
    /// The last install found for `source` and `mode`; classifying one opens its archives.
    install: std::sync::Mutex<Option<(String, GameMode, std::path::PathBuf)>>,
}

impl Default for Launcher {
    fn default() -> Self {
        Self {
            source: default_source(),
            mode: GameMode::default_for(pcx_mpq::Version::V1_29),
            log: Vec::new(),
            staging: false,
            content_editions: None,
            install: Default::default(),
        }
    }
}

impl Launcher {
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn test_source(source: String, expansion: bool) -> Self {
        let mut mode = GameMode::default_for(pcx_mpq::Version::V1_29);
        mode.addon = if expansion { Addon::Tft } else { Addon::Roc };
        Self {
            source,
            mode,
            log: Vec::new(),
            staging: false,
            content_editions: None,
            install: Default::default(),
        }
    }

    pub(crate) fn audio_selection(&self) -> (&str, GameMode) {
        (&self.source, self.mode)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn mode(&self) -> GameMode {
        self.mode
    }
    pub(crate) fn expansion(&self) -> bool {
        self.mode.addon == Addon::Tft
    }

    fn allows_addon(&self, addon: Addon) -> bool {
        self.content_editions.is_none_or(|e| e.allows(addon))
    }

    fn constrain_menu_edition(&mut self) {
        if let Some(editions) = self.content_editions
            && !editions.allows(self.mode.addon)
        {
            self.mode.addon = editions.preferred().unwrap_or(Addon::Roc);
        }
    }
}

#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Addon(Addon),
    Assets(AssetMode),
    Behaviour(Behaviour),
    RenderScale(u32),
    Page(Page),
    Motion,
    Stage,
    Menu,
}

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct LauncherInput;

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct MenuActions;

/// A line of the launcher that follows its state.
#[derive(Component, Clone, Copy)]
enum Readout {
    Title,
    Status,
    Art,
    Behaviour,
    Scale,
    Motion,
    Mode,
    Source,
    Detected,
    Log,
}

// ---------------------------------------------------------------- palette ---

// Text and background values are the web launcher tokens in web/index.html
// (:root), derived from docs/branding/peacecraft3-logo.png. The surfaces
// themselves are drawn by launch_gui/launcher_forge.wesl in the material of
// that logo. the_palette_is_readable_against_its_own_backgrounds pins contrast.
/// The menu's UI camera sits after the menu background (-1) and its sprite layers (0).
const MENU_UI_CAMERA_ORDER: isize = 1;
const BG_APP: Color = Color::srgb(0.0235, 0.0353, 0.0471); // #06090c
/// Lettering struck into gold.
const INK: Color = Color::srgb(0.07, 0.035, 0.01);
pub(crate) const TEXT: Color = Color::srgb(0.9098, 0.8627, 0.7333); // #e8dcbb
const TEXT_DIM: Color = Color::srgb(0.7216, 0.6588, 0.5333); // #b8a888
pub(crate) const WARN: Color = Color::srgb(1.0, 0.6980, 0.4784); // #ffb27a

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    /// Page titles and Play.
    Display,
    Text,
    /// Paths and log lines.
    Plain,
}

#[derive(Component)]
struct LauncherText(Face);

#[derive(Resource)]
struct LauncherFont {
    display: Handle<Font>,
    text: Handle<Font>,
    plain: Handle<Font>,
}

impl LauncherFont {
    fn face(&self, face: Face) -> Handle<Font> {
        match face {
            Face::Display => &self.display,
            Face::Text => &self.text,
            Face::Plain => &self.plain,
        }
        .clone()
    }
}

#[derive(Component)]
#[require(bevy::input_focus::tab_navigation::TabIndex)]
pub(crate) struct LauncherControl;

#[derive(Component)]
struct LauncherPanel;

/// The node the FDF control layer is built into; it covers the authored frame.
#[derive(Component)]
struct ControlRoot;

#[derive(Component)]
struct SettingsCog;

/// Full-window black clear behind the centered menu picture.
///
/// It is not the default UI camera. It runs only while a menu layer exists,
/// so the launcher's own clear stays in charge when the menu is gone.
#[derive(Component)]
struct MenuLetterbox;

#[derive(Component)]
struct MenuNotice;

#[derive(Component)]
pub(crate) struct ResolutionPopup;

#[derive(Component)]
struct PopupOwner(&'static str);

#[derive(Component)]
struct ResolutionChoice(crate::menu_screens::OfferedResolution);

#[derive(Component)]
struct DifficultyChoice(i32);

#[derive(Component)]
struct ShadowsChoice(usize);

#[derive(Component, Default)]
struct ResolutionScroll {
    viewport_size: Vec2,
    inverse_scale: f32,
}

#[derive(Component)]
struct ResolutionChoiceColours {
    normal: Color,
    highlight: Option<Color>,
}

/// Set once a label's runs exist, so it is filled once rather than every frame.
#[derive(Component)]
pub(crate) struct MenuTextFilled;

// --------------------------------------------------------------------- type

pub(crate) fn tint(s: impl Into<String>, size: f32, colour: Color) -> impl Bundle {
    styled(s, size, colour, Face::Text, bevy::text::FontWeight(500))
}

fn styled(
    s: impl Into<String>,
    size: f32,
    colour: Color,
    face: Face,
    weight: bevy::text::FontWeight,
) -> impl Bundle {
    (
        Text(s.into()),
        TextFont {
            // Share the viewport-scaled root font size with layout dimensions.
            font_size: bevy::text::FontSize::Rem(size / plate::BASE_REM),
            weight,
            ..default()
        },
        TextColor(colour),
        TextLayout::default().with_linebreak(bevy::text::LineBreak::WordOrCharacter),
        LauncherText(face),
        ZIndex(1),
    )
}

// -------------------------------------------------------------------- setup

/// The launcher window.
///
/// `canvas` is a CSS selector for an element that already exists. Only a browser
/// needs one: winit there creates the window *inside* a `<canvas>` and has
/// nothing else to attach to, while a desktop window is created on its own.
pub(crate) fn window_plugin(canvas: Option<&str>) -> WindowPlugin {
    WindowPlugin {
        primary_window: Some(Window {
            title: "peacecraft3 launcher".into(),
            resolution: (880u32, 860u32).into(),
            canvas: canvas.map(str::to_string),
            fit_canvas_to_parent: canvas.is_some(),
            ..default()
        }),
        ..default()
    }
}

/// Builds the launcher, with `configure` applied *before* the plugins.
///
/// That ordering is the point: Bevy builds an app's asset sources while
/// `AssetPlugin` initialises, so a caller that needs a source which is not the
/// platform default — a browser has no filesystem to read — has to register it
/// first. The explicitly configured map request handlers are installed afterwards.
pub fn app(window: WindowPlugin, configure: impl FnOnce(&mut App)) -> App {
    app_with_plugins(DefaultPlugins.set(window), configure)
}

pub(crate) fn app_with_plugins(
    plugins: bevy::app::PluginGroupBuilder,
    configure: impl FnOnce(&mut App),
) -> App {
    crate::campaign_workers::initialize();
    let mut app = App::new();
    (configure)(&mut app);
    peacecraft3::map_requests::install(&mut app);
    peacecraft3::campaign_startup::install(&mut app);
    crate::campaign_prepare::install(&mut app);
    crate::map_source_controls::install(&mut app);
    app.add_plugins(plugins);
    #[cfg(not(target_arch = "wasm32"))]
    app.add_plugins(fast_path::LauncherFastPathPlugin);
    app.init_resource::<bevy::picking::ordered::OrderedPointerInput>()
        .add_plugins(crate::menu_particle_order::MenuParticleOrderPlugin)
        .add_plugins(crate::menu_composition::MenuCompositionPlugin)
        .add_plugins(crate::mainmenu_scene::ParticleMaterialPlugin)
        .add_plugins(bevy::pbr::MaterialPlugin::<MenuMaterial>::default())
        .add_plugins(bevy::input_focus::tab_navigation::TabNavigationPlugin)
        .insert_resource(bevy::text::RemSize(plate::BASE_REM))
        .insert_resource(Launcher::default())
        .init_resource::<Readiness>()
        .init_resource::<MenuArtCache>()
        .init_resource::<MenuFontPolicy>()
        .init_resource::<SceneLoad>()
        .init_resource::<crate::menu_panel::LogoEntrance>()
        .init_resource::<AssetStoreRevision>()
        .init_resource::<crate::menu_screens::Navigation>()
        .add_observer(menu_acquire_focus)
        .add_observer(skip_light_clustering)
        .add_systems(Startup, (setup, use_cpu_light_clustering))
        .add_systems(
            Update,
            (
                (
                    launcher_typeface,
                    apply_clicks.in_set(LauncherInput),
                    apply_render_scale.in_set(LauncherInput),
                    look_for_game.run_if(launcher_is_shown),
                    render_status,
                    colour_picks,
                    finish_intro,
                    poll_asset_revision,
                    invalidate_on_asset_revision,
                    apply_menu_clicks.in_set(MenuActions),
                    menu_navigation_keys.run_if(menu_actions_allowed),
                    menu_arrow_and_enter_keys.run_if(menu_actions_allowed),
                )
                    .chain(),
                (
                    apply_menu_art,
                    advance_menu_fade,
                    process_panel_navigation,
                    build_control_layer,
                    build_setting_controls,
                    sync_settings_cog,
                    update_menu_notice,
                    apply_menu_text,
                    measure_screen_text,
                    position_screen_nodes,
                    initialize_menu_logo,
                    show_logo_for_screen,
                    position_menu_logo,
                    initialize_menu_scene,
                    sync_control_transition,
                    show_menu_or_launcher.after(peacecraft3::campaign_camera::CampaignCameraSet),
                    uncap_launcher,
                    scroll_launcher,
                    refresh.run_if(launcher_is_shown),
                    crate::button_actions::clear,
                )
                    .chain(),
            )
                .chain(),
        );
    ambience::install(&mut app);
    plate::install(&mut app);
    install_resolution_popup_input(&mut app);
    app.add_systems(
        PostUpdate,
        (
            reveal_launcher_focus
                .after(bevy::ui::UiSystems::Layout)
                .before(bevy::ui::UiSystems::PostLayout),
            space_menu_text
                .after(bevy::ui::widget::text_system)
                .in_set(crate::hud_render::SourceTextMetricsSet),
        ),
    );
    app.add_systems(
        Update,
        crate::mainmenu_scene::advance
            .after(show_menu_or_launcher)
            .run_if(resource_exists::<crate::mainmenu_scene::MainMenuScene>)
            .run_if(menu_is_visible),
    );
    app.add_systems(
        Update,
        crate::menu_sprites::advance
            .after(invalidate_on_asset_revision)
            .before(MenuActions)
            .before(menu_navigation_keys)
            .before(process_panel_navigation)
            .before(build_control_layer)
            .run_if(resource_exists::<crate::menu_sprites::MenuPanels>)
            .run_if(menu_is_visible),
    );
    app.add_systems(
        Update,
        crate::menu_sprites::follow_ui_viewport.after(show_menu_or_launcher),
    );
    app.add_systems(
        Update,
        crate::menu_fade::follow_ui_viewport.after(show_menu_or_launcher),
    );
    app.add_systems(
        Update,
        crate::menu_panel::advance_logo
            .after(show_logo_for_screen)
            .run_if(menu_is_visible),
    );
    // Application read/texture limits, independent of source terrain dimensions.
    peacecraft3::map_ground::install_with_budget(
        &mut app,
        16 << 20,
        pcx_gfx::GroundMemory {
            retained_bytes: 128 << 20,
            transient_bytes: 64 << 20,
        },
    );
    // Default zoom-list selection and config-read cap are explicit application policies.
    peacecraft3::campaign_camera::install(&mut app, 0, 64 * 1024);
    crate::campaign_actors::install(&mut app);
    crate::campaign_ground_lighting::install(&mut app);
    crate::internal_resolution::install(&mut app);
    crate::campaign_input::install(&mut app);
    crate::campaign_box_select::install(&mut app);
    crate::campaign_game_input::install(&mut app);
    crate::campaign_camera_input::install(&mut app);
    crate::campaign_cursor::install(&mut app);
    crate::campaign_selection_rules::install(&mut app);
    crate::campaign_diagnostics::install(&mut app);
    crate::campaign_hud::install(&mut app);
    crate::campaign_escape_menu::install(&mut app);
    crate::campaign_in_game_options::install(&mut app);
    crate::campaign_inventory::install(&mut app);
    crate::campaign_minimap::install(&mut app);
    crate::campaign_minimap_buttons::install(&mut app);
    crate::campaign_command_card::install(&mut app);
    crate::campaign_training_queue::install(&mut app);
    crate::campaign_selection::install(&mut app);
    crate::campaign_uber_splats::install(&mut app);
    crate::campaign_unit_shadows::install(&mut app);
    #[cfg(not(target_arch = "wasm32"))]
    crate::native_campaign::install(&mut app);
    #[cfg(not(target_arch = "wasm32"))]
    crate::custom_game_screen::install(&mut app);
    peacecraft3::campaign_presentation::install(&mut app);
    app.configure_sets(
        Update,
        LauncherInput
            .after(peacecraft3::campaign_presentation::CampaignPresentationSet)
            .run_if(campaign_is_hidden)
            .run_if(launcher_is_shown),
    );
    app.configure_sets(
        Update,
        MenuActions
            .after(peacecraft3::campaign_presentation::CampaignPresentationSet)
            .run_if(menu_actions_allowed),
    );
    // Scheduling granularity/work budgets are application policy, not original game rules.
    peacecraft3::campaign_runtime::install(
        &mut app,
        peacecraft3::campaign_runtime::CampaignRuntime::new(
            std::time::Duration::from_secs_f64(1.0 / 64.0),
            64,
            4096,
        ),
    );
    peacecraft3::campaign_loading::install(&mut app);
    crate::campaign_loading_view::install(&mut app);
    peacecraft3::campaign_score::install(&mut app);
    peacecraft3::campaign_score_assets::install(&mut app);
    crate::campaign_score_view::install(&mut app);
    crate::intro::install(&mut app);
    app.configure_sets(
        Update,
        crate::intro::IntroUpdate
            .after(LauncherInput)
            .before(finish_intro),
    );
    crate::menu_audio::install(&mut app);
    peacecraft3::script_audio::install(&mut app);
    crate::campaign_audio::install(&mut app);
    crate::campaign_ack::install(&mut app);
    crate::glue_menu::install(&mut app);
    crate::hud_render::install(&mut app);
    crate::campaign_messages::install(&mut app);
    crate::campaign_error_view::install(&mut app);
    crate::campaign_script_dialogs::install(&mut app);
    crate::campaign_leaderboards::install(&mut app);
    crate::tooltip::install(&mut app);
    crate::menu_settings::install(&mut app);
    #[cfg(not(target_arch = "wasm32"))]
    crate::startup_window::install(&mut app);
    app.add_systems(
        PostUpdate,
        synchronize_window_camera_size.before(bevy::camera::CameraUpdateSystems),
    );
    #[cfg(target_arch = "wasm32")]
    {
        app.init_resource::<MenuActionSnapshot>()
            .add_systems(Update, synchronize_local_demo.before(LauncherInput));
        app.add_systems(
            PostUpdate,
            publish_menu_snapshot
                .after(bevy::ui::UiSystems::PostLayout)
                .after(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
    }
    app
}

#[cfg(target_arch = "wasm32")]
#[derive(Resource, Default)]
struct MenuActionSnapshot(Option<serde_json::Value>);

#[cfg(target_arch = "wasm32")]
#[derive(SystemParam)]
struct DiagnosticInput<'w> {
    action: Res<'w, MenuActionSnapshot>,
    press: Res<'w, Messages<bevy::picking::events::PointerPress>>,
    release: Res<'w, Messages<bevy::picking::events::PointerRelease>>,
    click: Res<'w, Messages<bevy::picking::events::PointerClick>>,
    cancel: Res<'w, Messages<bevy::picking::events::PointerCancel>>,
    drag_end: Res<'w, Messages<bevy::picking::events::PointerDragEnd>>,
    state: Res<'w, bevy::picking::events::PointerState>,
    hover: Res<'w, bevy::picking::hover::HoverMap>,
    previous: Res<'w, bevy::picking::hover::PreviousHoverMap>,
}

#[cfg(target_arch = "wasm32")]
type DiagnosticControlData = (
    &'static ComputedNode,
    &'static bevy::ui::UiGlobalTransform,
    &'static InheritedVisibility,
    Option<&'static crate::glue_menu::GlueButton>,
    Option<&'static ResolutionChoice>,
    Option<&'static crate::menu_screens::SettingControl>,
    Option<&'static bevy::ui_widgets::SliderValue>,
    Has<SettingsCog>,
    Has<InteractionDisabled>,
    Has<bevy::ui::Pressed>,
    Option<&'static bevy::picking::hover::Hovered>,
);

#[cfg(target_arch = "wasm32")]
type DiagnosticLabelData = (
    &'static crate::glue_menu::GlueLabel,
    &'static Text,
    &'static ComputedNode,
    &'static bevy::ui::UiGlobalTransform,
    &'static InheritedVisibility,
    Option<&'static Children>,
    Option<&'static bevy::text::TextLayoutInfo>,
    Option<&'static bevy::ui::CalculatedClip>,
    Has<MenuTextFilled>,
);

#[cfg(target_arch = "wasm32")]
fn publish_menu_snapshot(
    navigation: Res<crate::menu_screens::Navigation>,
    controls: Query<DiagnosticControlData>,
    text: (
        Query<DiagnosticLabelData>,
        Query<&TextSpan>,
        Query<&ChildOf>,
    ),
    input: DiagnosticInput,
    menu: Query<(), With<MenuLayer>>,
    windows: Query<&Window>,
    camera: Query<&Camera, With<bevy::ui::IsDefaultUiCamera>>,
) {
    if !crate::browser::take_menu_snapshot_request() {
        return;
    }
    let (labels, spans, parents) = text;
    let target = |entity| {
        let owner = std::iter::once(entity)
            .chain(parents.iter_ancestors(entity))
            .take(64)
            .find_map(|entity| controls.get(entity).ok()?.3.map(|button| &button.frame));
        serde_json::json!({"entity":format!("{entity:?}"),"owner":owner,"textSpan":spans.contains(entity)})
    };
    let mouse = bevy::picking::pointer::PointerId::Mouse;
    let button = bevy::picking::pointer::PointerButton::Primary;
    let mouse_state = input.state.get(mouse, button);
    let picking = serde_json::json!({
        "press":input.press.iter_current_update_messages().take(16).map(|event|target(event.entity)).collect::<Vec<_>>(),
        "release":input.release.iter_current_update_messages().take(16).map(|event|target(event.entity)).collect::<Vec<_>>(),
        "click":input.click.iter_current_update_messages().take(16).map(|event|target(event.entity)).collect::<Vec<_>>(),
        "cancel":input.cancel.iter_current_update_messages().take(16).map(|event|target(event.entity)).collect::<Vec<_>>(),
        "dragEnd":input.drag_end.iter_current_update_messages().take(16).map(|event|target(event.entity)).collect::<Vec<_>>(),
        "pressing":mouse_state.map(|state|state.pressing.keys().take(16).copied().map(target).collect::<Vec<_>>()),
        "dragging":mouse_state.map(|state|state.dragging.keys().take(16).copied().map(target).collect::<Vec<_>>()),
        "hover":input.hover.get(&mouse).map(|hits|hits.keys().take(16).copied().map(target).collect::<Vec<_>>()),
        "previousHover":input.previous.get(&mouse).map(|hits|hits.keys().take(16).copied().map(target).collect::<Vec<_>>()),
        "recordLimit":16,
    });
    let offset = camera
        .iter()
        .next()
        .and_then(|c| c.viewport.as_ref())
        .map_or(Vec2::ZERO, |v| v.physical_position.as_vec2());
    let controls:Vec<_>=controls.iter().filter_map(|(node,transform,visible,button,choice,setting,value,cog,disabled,pressed,hovered)| {
        if !visible.get() || node.size().min_element()<=0.0 {return None;}
        let name=if let Some(button)=button {button.frame.clone()}else if let Some(choice)=choice {format!("ResolutionChoice:{}",choice.0.label)}else if cog {"PeaceCraftSettings".into()}else{return None;};
        let min=transform.transform_point2(-node.size()/2.0)+offset;
        let max=transform.transform_point2(node.size()/2.0)+offset;
        let slider=setting.and_then(|setting|match setting.widget {
            crate::menu_screens::Widget::Slider{min,max,step,..}=>Some(serde_json::json!({"min":min,"max":max,"step":step,"value":value.map(|v|v.0)})),
            _=>None,
        });
        Some(serde_json::json!({"name":name,"disabled":disabled,"pressed":pressed,"hovered":hovered.map(bevy::picking::hover::Hovered::get),"physicalCanvasRect":[min.x,min.y,max.x-min.x,max.y-min.y],"slider":slider}))
    }).collect();
    let labels: Vec<_> = labels.iter().map(|(label,text,node,transform,visible,children,layout,clip,filled)| {
        let mut runs=vec![text.0.as_str()];
        if let Some(children)=children {
            runs.extend(children.iter().filter_map(|entity|spans.get(entity).ok().map(|span|span.0.as_str())));
        }
        let min = transform.transform_point2(-node.size()/2.0) + offset;
        let max = transform.transform_point2(node.size()/2.0) + offset;
        serde_json::json!({"name":label.frame,"text":runs.concat(),"runs":runs.len(),"filled":filled,"visible":visible.get(),"glyphs":layout.map(|l|l.glyphs.len()),"layoutPixels":layout.map(|l|[l.size.x,l.size.y]),"clip":clip.map(|c|format!("{c:?}")),"physicalCanvasRect":[min.x,min.y,max.x-min.x,max.y-min.y]})
    }).collect();
    let canvas = windows
        .iter()
        .next()
        .map(|w| [w.physical_width(), w.physical_height()]);
    let viewport = camera
        .iter()
        .next()
        .and_then(Camera::physical_viewport_rect)
        .map(|rect| [rect.min.x, rect.min.y, rect.width(), rect.height()]);
    let pointer = windows.iter().next().map(|w|serde_json::json!({"scale":w.resolution.scale_factor(),"logical":w.cursor_position().map(|p|[p.x,p.y]),"physical":w.physical_cursor_position().map(|p|[p.x,p.y])}));
    crate::browser::publish_menu_snapshot(serde_json::json!({"screen":format!("{:?}",navigation.screen),"transitionActive":navigation.transition_active,"menuVisible":!menu.is_empty(),"draft":navigation.draft,"applied":navigation.applied,"notice":navigation.notice,"controls":controls,"labels":labels,"canvasPixels":canvas,"uiViewportPixels":viewport,"pointer":pointer,"lastAction":input.action.0.as_ref(),"picking":picking}).to_string());
}

#[cfg(target_arch = "wasm32")]
fn synchronize_local_demo(
    mut commands: Commands,
    mut launcher: ResMut<Launcher>,
    menu: Query<Entity, With<MenuLayer>>,
    picks: Query<(Entity, &Pick)>,
    buttons: Query<(Entity, &crate::glue_menu::GlueButton)>,
) {
    let (enabled, editions, requested) = crate::browser::take_demo_control();
    if !enabled {
        return;
    }
    launcher.content_editions = Some(editions);
    launcher.constrain_menu_edition();
    for (entity, pick) in &picks {
        let disabled = match pick {
            Pick::Addon(addon) => !editions.allows(*addon),
            Pick::Menu => !editions.allows(launcher.mode.addon),
            _ => continue,
        };
        if disabled {
            commands.entity(entity).insert(InteractionDisabled);
        } else {
            commands.entity(entity).remove::<InteractionDisabled>();
        }
    }
    for (entity, button) in &buttons {
        if button.frame == "EditionButton" {
            if editions.roc && editions.tft {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
        }
    }
    if editions.preferred().is_none() {
        for entity in &menu {
            commands.entity(entity).despawn();
        }
    } else if let Some(addon) = requested.filter(|a| editions.allows(*a)) {
        launcher.mode.addon = addon;
        if menu.is_empty() {
            spawn_main_menu(&mut commands);
        }
    }
    crate::browser::publish_demo_edition(launcher.mode.addon);
}

fn default_source() -> String {
    for key in ["PEACECRAFT3_INSTALL", "PEACECRAFT3_LEGACY_DIR"] {
        if let Ok(path) = std::env::var(key)
            && classify(&path).is_ok()
        {
            return path;
        }
    }
    for c in [
        "/home/maci/Faugus/battle-net/drive_c/Program Files (x86)",
        "/home/maci/Desktop/peacecraft3/wc3/game/app",
    ] {
        if classify(c).is_ok() {
            return c.to_string();
        }
    }
    "wc3/game/app".to_string()
}

pub(crate) fn selected_install(launcher: &Launcher) -> Option<std::path::PathBuf> {
    let mut cached = launcher
        .install
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((source, mode, path)) = cached.as_ref()
        && *source == launcher.source
        && *mode == launcher.mode
    {
        return Some(path.clone());
    }
    let found = match classify(&launcher.source).ok()? {
        crate::launch::Source::Directory(path) => Some(path),
        crate::launch::Source::BattleNet(path) => {
            crate::launch::pick_product(&path, &launcher.mode).ok()
        }
        crate::launch::Source::Iso(_) => None,
    };
    // A missing install is not cached, so one that appears is found on the next call.
    *cached = found
        .clone()
        .map(|path| (launcher.source.clone(), launcher.mode, path));
    found
}

fn setup(
    mut commands: Commands,
    l: Res<Launcher>,
    mut fonts: ResMut<Assets<Font>>,
    mut images: ResMut<Assets<Image>>,
    mut logos: ResMut<Assets<ambience::LogoMaterial>>,
) {
    commands.insert_resource(LauncherFont {
        display: fonts.add(Font::from_bytes(
            include_bytes!("../art/GrenzeGotisch.ttf").to_vec(),
        )),
        text: fonts.add(Font::from_bytes(
            include_bytes!("../art/Grenze.ttf").to_vec(),
        )),
        plain: fonts.add(Font::from_bytes(
            include_bytes!("../art/DejaVuSans.ttf").to_vec(),
        )),
    });
    commands.spawn((
        Camera2d,
        MenuLetterbox,
        MenuColourCamera,
        Camera {
            // Before the menu background (-1). Clears the bars outside the
            // centered 4:3 picture. Inactive until a menu layer exists.
            order: -2,
            is_active: false,
            clear_color: bevy::camera::ClearColorConfig::Custom(Color::srgb(0.0, 0.0, 0.0)),
            ..default()
        },
    ));
    commands.spawn((
        Camera2d,
        bevy::ui::IsDefaultUiCamera,
        Camera {
            // After the menu background (-1) and its sprite layers (0).
            order: MENU_UI_CAMERA_ORDER,
            clear_color: bevy::camera::ClearColorConfig::Custom(BG_APP),
            ..default()
        },
    ));

    commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                min_width: Val::Rem(0.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                overflow: Overflow::scroll_y(),
                ..default()
            },
            LauncherPanel,
            Hovered::default(),
            ScrollPosition::default(),
            bevy::input_focus::tab_navigation::TabGroup::new(0),
        ))
        .with_children(|root| {
            plate::build(root, &l, ambience::logo_node(&mut images, &mut logos));
        });

    // PeaceCraft settings precede the original menu; Main menu opens it.
}

fn launcher_typeface(
    font: Res<LauncherFont>,
    mut texts: Query<(&mut TextFont, &LauncherText), Added<LauncherText>>,
) {
    for (mut text, face) in &mut texts {
        text.font = bevy::text::FontSource::Handle(font.face(face.0));
    }
}

/// Draws the original main menu over the staging panel.
///
/// The frames, the art and the labels are the original's, taken from
/// `UI\FrameDef\Glue\MainMenu.fdf` and `UI\FrameDef\GlobalStrings.fdf` — see
/// [`crate::mainmenu`] for the measured offsets. Where the install has the art
/// it is decoded through `pcx_gfx` and used as the button's real image; where it
/// does not, that is reported in the log rather than drawn as a rectangle that
/// merely resembles the original.
fn spawn_main_menu(commands: &mut Commands) {
    // The frames are spawned here; their art is applied by [`apply_menu_art`]
    // afterwards. It has to be deferred because a browser cannot read the
    // install paths at startup — the page fetches the originals and hands them
    // over a moment later — so an art-less first frame is the correct state on
    // the way to an art-full one, not a failure.

    commands
        .spawn((
            Node {
                display: Display::Grid,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                grid_template_columns: vec![GridTrack::percent(100.0)],
                grid_template_rows: vec![GridTrack::percent(100.0)],
                ..default()
            },
            MenuLayer,
            bevy::input_focus::tab_navigation::TabGroup {
                modal: true,
                ..default()
            },
        ))
        .with_children(|root| {
            // The FDF control layer is built into this once the frame
            // definitions are readable; see `build_control_layer`.
            root.spawn((
                Node {
                    grid_row: GridPlacement::start(1),
                    grid_column: GridPlacement::start(1),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                ControlRoot,
                Pickable::IGNORE,
            ));
            root.spawn((
                Node {
                    grid_row: GridPlacement::start(1),
                    grid_column: GridPlacement::start(1),
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::FlexStart,
                    ..default()
                },
                LogoLayer,
                Pickable::IGNORE,
                ZIndex(1),
            ));
            root.spawn((
                Button,
                SettingsCog,
                Pickable::default(),
                Name::new("PeaceCraft settings"),
                Hovered::default(),
                bevy::input_focus::tab_navigation::TabIndex(i32::MAX),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Rem(0.75),
                    bottom: Val::Rem(0.75),
                    width: Val::Rem(2.5),
                    height: Val::Rem(2.5),
                    padding: UiRect::all(Val::Rem(0.375)),
                    ..default()
                },
                BackgroundColor(Color::NONE),
                ZIndex(10),
            ));
            root.spawn((
                Text::new(""),
                MenuNotice,
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Rem(4.0),
                    bottom: Val::Rem(0.75),
                    max_width: Val::Percent(75.0),
                    ..default()
                },
                TextFont {
                    // Project status text must not inherit the game's root font size.
                    font_size: bevy::text::FontSize::Px(14.0),
                    ..default()
                },
                TextColor(menu_colour(TEXT.to_srgba().to_f32_array())),
                ZIndex(10),
            ));
        });
}

type SettingsCogData = (
    Entity,
    &'static mut Node,
    &'static mut Visibility,
    &'static mut Pickable,
    &'static mut bevy::input_focus::tab_navigation::TabIndex,
    &'static mut bevy::a11y::AccessibilityNode,
    Has<InteractionDisabled>,
);

fn sync_settings_cog(
    navigation: Res<crate::menu_screens::Navigation>,
    mut commands: Commands,
    mut cogs: Query<SettingsCogData, With<SettingsCog>>,
    mut focus: Option<ResMut<bevy::input_focus::InputFocus>>,
) {
    let enabled = navigation.screen == crate::menu_screens::Screen::Main;
    for (entity, mut node, mut visibility, mut pickable, mut tab, mut accessible, disabled) in
        &mut cogs
    {
        let display = if enabled {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let desired = if enabled {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != desired {
            *visibility = desired;
        }
        let desired = if enabled {
            Pickable::default()
        } else {
            Pickable::IGNORE
        };
        if *pickable != desired {
            *pickable = desired;
        }
        let desired = if enabled { i32::MAX } else { -1 };
        if tab.0 != desired {
            tab.0 = desired;
        }
        if enabled {
            if accessible.is_hidden() {
                accessible.clear_hidden();
            }
            if accessible.is_disabled() {
                accessible.clear_disabled();
            }
            if disabled {
                commands.entity(entity).remove::<InteractionDisabled>();
            }
        } else {
            if !accessible.is_hidden() {
                accessible.set_hidden();
            }
            if !accessible.is_disabled() {
                accessible.set_disabled();
            }
            if !disabled {
                commands.entity(entity).insert(InteractionDisabled);
            }
            commands.entity(entity).remove::<bevy::ui::Pressed>();
            if let Some(focus) = focus.as_deref_mut()
                && focus.get() == Some(entity)
            {
                focus.clear();
            }
        }
    }
}

#[derive(SystemParam)]
struct MenuNoticeState<'w, 's> {
    navigation: Res<'w, crate::menu_screens::Navigation>,
    cache: Res<'w, MenuArtCache>,
    resolution_controls: Query<
        'w,
        's,
        (
            Entity,
            &'static crate::glue_menu::GlueButton,
            &'static Hovered,
        ),
    >,
    resolution_popups: Query<'w, 's, (), With<ResolutionPopup>>,
    previewed: Query<
        'w,
        's,
        (
            &'static Hovered,
            &'static crate::menu_settings::preview::Control,
        ),
        With<InteractionDisabled>,
    >,
}

fn update_menu_notice(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut icon: Local<Option<Handle<Image>>>,
    mut cogs: Query<(Entity, &Hovered, &mut bevy::a11y::AccessibilityNode), With<SettingsCog>>,
    mut labels: Query<&mut Text, With<MenuNotice>>,
    state: MenuNoticeState,
    focus: (
        Option<Res<bevy::input_focus::InputFocus>>,
        Option<Res<bevy::input_focus::InputFocusVisible>>,
    ),
) {
    let MenuNoticeState {
        navigation,
        cache,
        previewed,
        resolution_controls,
        resolution_popups,
    } = state;
    if icon.is_none() {
        // Project-owned vector geometry rasterized here, independent of game
        // fonts or proprietary artwork. Supersampling gives a crisp small cog.
        let side = 64u32;
        let mut rgba = vec![0u8; (side * side * 4) as usize];
        for y in 0..side {
            for x in 0..side {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - Vec2::splat(side as f32 / 2.0);
                let radius = p.length();
                let angle = p.y.atan2(p.x);
                let outer = if (angle * 8.0).cos() > 0.25 {
                    28.0
                } else {
                    23.0
                };
                if radius < outer && radius > 11.0 {
                    let at = ((y * side + x) * 4) as usize;
                    rgba[at..at + 4].copy_from_slice(&[225, 212, 176, 255]);
                }
            }
        }
        *icon = Some(images.add(Image::new(
            bevy::render::render_resource::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            bevy::render::render_resource::TextureDimension::D2,
            rgba,
            bevy::render::render_resource::TextureFormat::Rgba8Unorm,
            bevy::asset::RenderAssetUsages::default(),
        )));
    }
    let focused = focus
        .0
        .as_ref()
        .and_then(|f| f.get())
        .filter(|_| focus.1.as_ref().is_some_and(|v| v.0));
    for (entity, hovered, mut accessible) in &mut cogs {
        accessible.0.set_label("PeaceCraft settings");
        // The hit target, tab order, and name stay. Idle frames do not paint
        // the gear or its panel over the original scene.
        let shown = hovered.get() || focused == Some(entity);
        commands.entity(entity).insert((
            ImageNode::new(icon.as_ref().unwrap().clone()).with_color(Color::srgba(
                1.0,
                1.0,
                1.0,
                if shown { 1.0 } else { 0.0 },
            )),
            Outline {
                width: Val::Px(if focused == Some(entity) { 2.0 } else { 0.0 }),
                offset: Val::Px(2.0),
                color: menu_colour(TEXT.to_srgba().to_f32_array()),
            },
        ));
    }
    let inspecting_resolution = navigation.screen
        == crate::menu_screens::Screen::Options(crate::menu_screens::Page::Video)
        && (!resolution_popups.is_empty()
            || resolution_controls.iter().any(|(entity, button, hovered)| {
                button.frame == "ResolutionMenu" && (hovered.get() || focused == Some(entity))
            }));
    let status = if navigation.notice.is_empty() && inspecting_resolution {
        &navigation.display_notice
    } else {
        &navigation.notice
    };
    for mut label in &mut labels {
        let text = crate::menu_settings::preview::notice(
            status,
            navigation.screen == crate::menu_screens::Screen::Main
                && cogs.iter().any(|(e, h, _)| h.get() || focused == Some(e)),
            matches!(navigation.screen, crate::menu_screens::Screen::Options(_)),
            previewed
                .iter()
                .find_map(|(hovered, control)| hovered.get().then_some(control)),
            &cache.preview,
        );
        if label.0 != text {
            label.0 = text;
        }
    }
}

fn menu_navigation_keys(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
    popups: Query<(Entity, Option<&PopupOwner>), With<ResolutionPopup>>,
    mut backend: ResMut<crate::menu_settings::Backend>,
    mut pending_click: Option<ResMut<crate::menu_audio::PendingMenuClick>>,
) {
    let mut queue_click = || {
        if let Some(pending) = pending_click.as_deref_mut() {
            pending.0 = true;
        }
    };
    if backend.applying_resolution() {
        if keys.just_pressed(KeyCode::Escape) {
            backend.cancel_resolution();
            queue_click();
        }
        return;
    }
    if navigation.transition_active || navigation.requested.is_some() {
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && !popups.is_empty() {
        let owner = popups
            .iter()
            .next()
            .and_then(|(_, owner)| owner.map(|owner| owner.0))
            .unwrap_or("ResolutionMenu");
        for (entity, _) in &popups {
            commands.entity(entity).despawn();
        }
        focus_popup_control(&mut commands, owner);
        queue_click();
        return;
    }
    if keys.just_pressed(KeyCode::Escape) && navigation.screen != crate::menu_screens::Screen::Main
    {
        navigation.action("CancelButton");
        queue_click();
    }
}

type MenuOrPopupFilter = Or<(With<MenuLayer>, With<ResolutionPopup>)>;

#[derive(bevy::ecs::system::SystemParam)]
struct MenuKeyboardFocus<'w, 's> {
    focus: ResMut<'w, bevy::input_focus::InputFocus>,
    visible: Option<ResMut<'w, bevy::input_focus::InputFocusVisible>>,
    tab: bevy::input_focus::tab_navigation::TabNavigation<'w, 's>,
    buttons: Query<'w, 's, (), (With<Button>, Without<InteractionDisabled>)>,
    popups: Query<'w, 's, (), With<ResolutionPopup>>,
    menus: Query<'w, 's, (), MenuOrPopupFilter>,
    parents: Query<'w, 's, &'static ChildOf>,
}

/// Handles `ArrowUp`/`ArrowDown` focus navigation and `Enter`/`NumpadEnter` activation
/// for glue menus and open popups (`ResolutionMenu`, `DifficultySelect`, etc.).
fn menu_arrow_and_enter_keys(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    navigation: Res<crate::menu_screens::Navigation>,
    backend: Res<crate::menu_settings::Backend>,
    mut state: MenuKeyboardFocus,
) {
    if backend.applying_resolution()
        || navigation.transition_active
        || navigation.requested.is_some()
    {
        return;
    }
    if keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]) {
        return;
    }
    let Some(focused) = state.focus.get() else {
        return;
    };
    let in_menu = std::iter::once(focused)
        .chain(state.parents.iter_ancestors(focused))
        .any(|entity| state.menus.contains(entity));
    if !in_menu {
        return;
    }
    let popup_open = !state.popups.is_empty();
    let allow_arrows = popup_open || navigation.screen != crate::menu_screens::Screen::Skirmish;
    if allow_arrows {
        let down = keys.just_pressed(KeyCode::ArrowDown);
        let up = keys.just_pressed(KeyCode::ArrowUp);
        if down != up {
            let action = if down {
                bevy::input_focus::tab_navigation::NavAction::Next
            } else {
                bevy::input_focus::tab_navigation::NavAction::Previous
            };
            if let Ok(target) = state.tab.navigate(&state.focus, action) {
                state
                    .focus
                    .set(target, bevy::input_focus::FocusCause::Navigated);
                if let Some(visible) = state.visible.as_mut() {
                    visible.0 = true;
                }
            }
            return;
        }
    }
    if (keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter))
        && state.buttons.contains(focused)
    {
        commands.trigger(bevy::ui_widgets::Activate { entity: focused });
    }
}

type MenuFocusRoot = Or<(
    With<MenuLayer>,
    With<crate::campaign_escape_menu::EscapeRoot>,
)>;

/// No scene here carries a Bevy light, light probe or decal, so a view needs no cluster grid.
/// `ClusterConfig::None` works only with CPU clustering (with GPU clustering the first capture
/// never completes), which [`use_cpu_light_clustering`] selects; GPU clustering allocated about
/// 1.5MB of buffers per frame in the campaign scene.
fn skip_light_clustering(add: On<Add<Camera3d>>, mut commands: Commands) {
    commands
        .entity(add.entity)
        .insert(bevy::light::cluster::ClusterConfig::None);
}

fn use_cpu_light_clustering(settings: Option<ResMut<bevy::light::cluster::GlobalClusterSettings>>) {
    if let Some(mut settings) = settings {
        settings.gpu_clustering = None;
    }
}

fn menu_acquire_focus(
    mut event: On<bevy::input_focus::AcquireFocus>,
    menus: Query<Entity, MenuFocusRoot>,
    popups: Query<(Entity, Option<&PopupOwner>), With<ResolutionPopup>>,
    parents: Query<&ChildOf>,
    enabled: Query<
        (),
        (
            With<bevy::input_focus::tab_navigation::TabIndex>,
            Without<InteractionDisabled>,
        ),
    >,
    focus: Res<bevy::input_focus::InputFocus>,
    mut commands: Commands,
) {
    let target = event.original_event_target();
    let Some(menu) = std::iter::once(target)
        .chain(parents.iter_ancestors(target))
        .find(|entity| menus.contains(*entity))
    else {
        return;
    };
    // AcquireFocus is emitted by PointerFocusPlugin on press. Handle only the
    // original menu's popup; ordinary launcher/window focus keeps its policy.
    if let Some((popup, owner)) = popups
        .iter()
        .find(|(popup, _)| parents.iter_ancestors(*popup).any(|entity| entity == menu))
        && target != popup
        && !parents.iter_ancestors(target).any(|entity| entity == popup)
    {
        event.propagate(false);
        let owner = owner.map_or("ResolutionMenu", |owner| owner.0);
        commands.entity(popup).despawn();
        // Deferred restoration also wins if the standard focus resolver already
        // focused an ordinary menu control at this same event target.
        focus_popup_control(&mut commands, owner);
        return;
    }
    // A blank click bubbles beyond every TabIndex. Retain the current enabled
    // menu control before the request reaches the window's focus-clear handler.
    if event.focused_entity == menu
        && let Some(current) = focus.get()
        && enabled.contains(current)
        && parents.iter_ancestors(current).any(|entity| entity == menu)
    {
        event.propagate(false);
    }
}

fn focus_popup_control(commands: &mut Commands, frame: &'static str) {
    commands.queue(move |world: &mut World| {
        let target = world
            .query::<(Entity, &crate::glue_menu::GlueButton)>()
            .iter(world)
            .find_map(|(entity, button)| (button.frame == frame).then_some(entity));
        if let Some(target) = target
            && let Some(mut focus) = world.get_resource_mut::<bevy::input_focus::InputFocus>()
        {
            focus.set(target, bevy::input_focus::FocusCause::Auto);
        }
    });
}

struct PopupShell {
    scroller: Entity,
    style: crate::menu_text::TextStyle,
    highlight: Option<Color>,
    font: Handle<Font>,
    height: f32,
}

/// Spawns the shared FDF-driven popup chrome used by `ResolutionMenu` and `DifficultySelect`.
fn spawn_popup_shell(
    commands: &mut Commands,
    root: Entity,
    cache: &MenuArtCache,
    frame: &'static str,
    title: &'static str,
    row_count: usize,
) -> Result<PopupShell, String> {
    let fdf = cache
        .fdf
        .as_ref()
        .ok_or("Screen definitions are still loading")?;
    let rect = fdf
        .rect(frame, (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H))
        .map_err(|e| e.to_string())?;
    let menu = fdf
        .string(frame, "PopupMenuFrame")
        .ok_or_else(|| format!("{frame} has no popup definition"))?;
    let height = match fdf
        .numbers(&menu, "MenuItemHeight")
        .map_err(|e| e.to_string())?
        .as_deref()
    {
        Some([value]) if value.is_finite() && *value > 0.0 => *value,
        _ => return Err(format!("{frame} popup has no valid authored item height")),
    };
    let menu_border = match fdf
        .numbers(&menu, "MenuBorder")
        .map_err(|e| e.to_string())?
        .as_deref()
    {
        None => 0.0,
        Some([value]) if value.is_finite() && *value >= 0.0 => *value,
        _ => return Err(format!("{frame} popup has no valid authored menu border")),
    };
    let backdrop_frame = fdf
        .string(&menu, "ControlBackdrop")
        .ok_or_else(|| format!("{frame} popup {menu} has no control backdrop"))?;
    if crate::glue_menu::backdrop(fdf, &backdrop_frame)
        .map_err(|error| error.to_string())?
        .is_none()
    {
        return Err(format!(
            "{frame} popup backdrop {backdrop_frame} draws nothing"
        ));
    }
    let style = crate::menu_text::render_style(fdf, &menu)?;
    let highlight = match fdf
        .numbers(&menu, "MenuTextHighlightColor")
        .map_err(|error| error.to_string())?
        .as_deref()
    {
        None => None,
        Some([r, g, b, a])
            if [*r, *g, *b, *a]
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value)) =>
        {
            Some(menu_colour([*r, *g, *b, *a]))
        }
        _ => return Err(format!("{menu}: invalid MenuTextHighlightColor")),
    };
    let font = cache
        .fonts
        .get(&style.font)
        .ok_or("The menu font is still loading")?
        .clone();
    let list_height = height * row_count as f32 + menu_border * 2.0;
    let visible_height = list_height.min(rect.bottom);
    if !list_height.is_finite()
        || visible_height <= menu_border * 2.0
        || !rect.width.is_finite()
        || rect.width <= menu_border * 2.0
    {
        return Err(format!(
            "{frame} popup has no room for its authored rows and border"
        ));
    }
    let popup_node = Node {
        position_type: PositionType::Absolute,
        left: Val::Percent(rect.left / crate::mainmenu::FRAME_W * 100.0),
        top: Val::Percent(
            (crate::mainmenu::FRAME_H - rect.bottom) / crate::mainmenu::FRAME_H * 100.0,
        ),
        width: Val::Percent(rect.width / crate::mainmenu::FRAME_W * 100.0),
        height: Val::Vh(visible_height / crate::mainmenu::FRAME_H * 100.0),
        overflow: Overflow::clip(),
        ..default()
    };
    let popup = commands
        .spawn((
            ResolutionPopup,
            PopupOwner(frame),
            Name::new(title),
            bevy::input_focus::tab_navigation::TabGroup {
                order: 1,
                modal: true,
            },
            popup_node,
            Hovered::default(),
            ZIndex(30),
        ))
        .id();
    commands.entity(root).add_child(popup);
    if let Err(error) = crate::glue_menu::decorate_setting(
        commands,
        popup,
        fdf,
        &menu,
        Vec2::new(rect.width, visible_height),
    ) {
        commands.entity(popup).despawn();
        return Err(error.to_string());
    }
    // MENU's one convertY border is a physical-height-derived inset on both axes.
    let inset = Val::Vh(menu_border / crate::mainmenu::FRAME_H * 100.0);
    let scroller = commands
        .spawn((
            ResolutionScroll::default(),
            Node {
                position_type: PositionType::Absolute,
                left: inset,
                right: inset,
                top: inset,
                bottom: inset,
                overflow: Overflow::scroll_y(),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Stretch,
                ..default()
            },
            Hovered::default(),
            ScrollPosition::default(),
        ))
        .id();
    commands.entity(popup).add_child(scroller);
    Ok(PopupShell {
        scroller,
        style,
        highlight,
        font,
        height,
    })
}

/// The selected MENU supplies its backdrop, row size, border and text highlight.
fn open_resolutions(
    commands: &mut Commands,
    root: Entity,
    cache: &MenuArtCache,
    navigation: &crate::menu_screens::Navigation,
) -> Result<(), String> {
    let PopupShell {
        scroller,
        style,
        highlight,
        font,
        height,
    } = spawn_popup_shell(
        commands,
        root,
        cache,
        "ResolutionMenu",
        crate::menu_screens::resolution_popup_title(&navigation.resolutions),
        navigation.resolutions.len(),
    )?;
    let initial_focus = navigation
        .resolutions
        .iter()
        .position(|offer| navigation.resolution_highlighted(offer))
        .unwrap_or(0);
    for (index, offer) in navigation.resolutions.iter().enumerate() {
        let row = Node {
            min_height: Val::Vh(height / crate::mainmenu::FRAME_H * 100.0),
            flex_shrink: 0.0,
            align_items: AlignItems::FlexStart,
            ..default()
        };
        let choice = commands
            .spawn((
                Button,
                Hovered::default(),
                ResolutionChoice(offer.clone()),
                ResolutionChoiceColours {
                    normal: menu_colour(style.colour),
                    highlight,
                },
                Name::new(offer.label.clone()),
                bevy::input_focus::tab_navigation::TabIndex(
                    i32::try_from(index).map_err(|_| "Too many display modes")?,
                ),
                row,
            ))
            .with_child((
                Text::new(offer.label.clone()),
                TextFont {
                    font: font.clone().into(),
                    font_size: bevy::text::FontSize::Vh(
                        style.height / crate::mainmenu::FRAME_H * 100.0,
                    ),
                    ..default()
                },
                TextColor(menu_colour(style.colour)),
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(scroller).add_child(choice);
        if index == initial_focus {
            commands.queue(move |world: &mut World| {
                if let Some(mut focus) = world.get_resource_mut::<bevy::input_focus::InputFocus>() {
                    focus.set(choice, bevy::input_focus::FocusCause::Auto);
                }
            });
        }
    }
    Ok(())
}

/// Opens the two-choice (`NORMAL`, `HARD`) campaign difficulty popup (`0x558033..0x55808d`).
fn open_difficulty_popup(
    commands: &mut Commands,
    root: Entity,
    cache: &MenuArtCache,
    navigation: &crate::menu_screens::Navigation,
) -> Result<(), String> {
    let labels = navigation
        .difficulty_labels
        .as_ref()
        .ok_or("Difficulty labels are still loading")?;
    let PopupShell {
        scroller,
        style,
        highlight,
        font,
        height,
    } = spawn_popup_shell(
        commands,
        root,
        cache,
        crate::menu_settings::DIFFICULTY_CONTROL,
        "DifficultySelect",
        labels.len(),
    )?;
    let selected = crate::menu_settings::selected_difficulty(navigation);
    let items = [
        (crate::menu_settings::DIFFICULTY_NORMAL, &labels[0]),
        (crate::menu_settings::DIFFICULTY_HARD, &labels[1]),
    ];
    for (index, (value, label)) in items.into_iter().enumerate() {
        let row = Node {
            min_height: Val::Vh(height / crate::mainmenu::FRAME_H * 100.0),
            flex_shrink: 0.0,
            align_items: AlignItems::FlexStart,
            ..default()
        };
        let choice = commands
            .spawn((
                Button,
                Hovered::default(),
                DifficultyChoice(value),
                ResolutionChoiceColours {
                    normal: menu_colour(style.colour),
                    highlight,
                },
                Name::new(label.clone()),
                bevy::input_focus::tab_navigation::TabIndex(index as i32),
                row,
            ))
            .with_child((
                Text::new(label.clone()),
                TextFont {
                    font: font.clone().into(),
                    font_size: bevy::text::FontSize::Vh(
                        style.height / crate::mainmenu::FRAME_H * 100.0,
                    ),
                    ..default()
                },
                TextColor(menu_colour(style.colour)),
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(scroller).add_child(choice);
        if value == selected {
            commands.queue(move |world: &mut World| {
                if let Some(mut focus) = world.get_resource_mut::<bevy::input_focus::InputFocus>() {
                    focus.set(choice, bevy::input_focus::FocusCause::Auto);
                }
            });
        }
    }
    Ok(())
}

/// Opens the two-choice (`OFF`, `ON`) unit-shadows popup from `OptionsMenu.fdf`.
fn open_shadows_popup(
    commands: &mut Commands,
    root: Entity,
    cache: &MenuArtCache,
    navigation: &crate::menu_screens::Navigation,
) -> Result<(), String> {
    let fdf = cache
        .fdf
        .as_ref()
        .ok_or("Screen definitions are still loading")?;
    let strings = cache
        .strings
        .as_deref()
        .ok_or("Localized strings are still loading")?;
    let frame = crate::menu_settings::video::SHADOWS_MENU;
    let Some(crate::menu_screens::Widget::Popup { choices }) =
        crate::menu_screens::widget(fdf, frame).map_err(|e| e.to_string())?
    else {
        return Err(format!("{frame}: missing authored popup widget"));
    };
    let labels = crate::menu_settings::video::choice_labels(&choices, strings)?;
    let PopupShell {
        scroller,
        style,
        highlight,
        font,
        height,
    } = spawn_popup_shell(commands, root, cache, frame, frame, labels.len())?;
    let initial_focus = usize::from(
        navigation
            .draft
            .toggles
            .get(frame)
            .or_else(|| navigation.applied.toggles.get(frame))
            .copied()
            .unwrap_or(true),
    );
    for (index, label) in labels.into_iter().enumerate() {
        let choice = commands
            .spawn((
                Button,
                Hovered::default(),
                ShadowsChoice(index),
                ResolutionChoiceColours {
                    normal: menu_colour(style.colour),
                    highlight,
                },
                Name::new(label.clone()),
                bevy::input_focus::tab_navigation::TabIndex(index as i32),
                Node {
                    min_height: Val::Vh(height / crate::mainmenu::FRAME_H * 100.0),
                    flex_shrink: 0.0,
                    align_items: AlignItems::FlexStart,
                    ..default()
                },
            ))
            .with_child((
                Text::new(label),
                TextFont {
                    font: font.clone().into(),
                    font_size: bevy::text::FontSize::Vh(
                        style.height / crate::mainmenu::FRAME_H * 100.0,
                    ),
                    ..default()
                },
                TextColor(menu_colour(style.colour)),
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(scroller).add_child(choice);
        if index == initial_focus {
            commands.queue(move |world: &mut World| {
                if let Some(mut focus) = world.get_resource_mut::<bevy::input_focus::InputFocus>() {
                    focus.set(choice, bevy::input_focus::FocusCause::Auto);
                }
            });
        }
    }
    Ok(())
}

/// Marker for the menu layer, so it can be dismissed once a choice is made.
#[derive(Component)]
pub(crate) struct MenuLayer;

#[derive(Component)]
struct LogoLayer;

#[derive(Resource, Default)]
struct SceneLoad {
    finished: bool,
    addon: Option<Addon>,
    owner: Option<BackdropOwner>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackdropOwner {
    Glue,
    Campaign(usize),
}

/// The page's asset-store generation, or `0` when there is no store to ask.
///
/// A browser replaces its served assets when the user imports a local ISO, so the
/// caches have to notice. Native reads a staged install that does not change under
/// it, hence the constant.
#[cfg(target_arch = "wasm32")]
fn asset_revision() -> u32 {
    crate::browser::asset_revision()
}
#[cfg(not(target_arch = "wasm32"))]
fn asset_revision() -> u32 {
    0
}

/// Drops everything decoded from the page's asset store when that store is
/// replaced, so an imported local ISO is not masked by whatever was served first.
///
/// The art and frame caches are cleared here; the logo and the 3D scene rebuild
/// themselves because their own systems re-run once their entity and resource are
/// gone, which is why this only marks them stale rather than reconstructing them.
/// Nothing restarts the app: the FPS overlay, the settings, the input state and the
/// Edition selection are all untouched.
/// The current asset-store generation, refreshed from the platform once a frame.
///
/// Kept as a resource so the invalidation is a plain comparison that a test can
/// drive: [`asset_revision`] is a platform call that native cannot vary.
#[derive(Resource, Default)]
pub(crate) struct AssetStoreRevision(u32);

/// Refreshes [`AssetStoreRevision`] from the platform.
fn poll_asset_revision(mut revision: ResMut<AssetStoreRevision>) {
    let next = asset_revision();
    if revision.0 != next {
        revision.0 = next;
    }
}

#[derive(SystemParam)]
struct MenuInvalidationQueries<'w, 's> {
    logos: Query<'w, 's, Entity, With<crate::menu_panel::MenuLogo>>,
    scene_entities: Query<'w, 's, Entity, With<crate::mainmenu_scene::MainMenuSceneEntity>>,
    controls: Query<'w, 's, (Entity, Option<&'static Children>), With<ControlRoot>>,
    glue: ResMut<'w, crate::glue_menu::GlueImages>,
}

fn invalidate_on_asset_revision(
    mut commands: Commands,
    revision: Res<AssetStoreRevision>,
    mut cache: ResMut<MenuArtCache>,
    mut scene: ResMut<SceneLoad>,
    queries: MenuInvalidationQueries,
    navigation: Option<ResMut<crate::menu_screens::Navigation>>,
) {
    let MenuInvalidationQueries {
        logos,
        scene_entities,
        controls,
        mut glue,
    } = queries;
    if cache.revision == revision.0 {
        return;
    }
    cache.revision = revision.0;
    if let Some(mut navigation) = navigation {
        navigation.reset_panels();
        navigation.difficulty_labels = None;
    }
    // Everything decoded or derived from the old store goes, including the
    // texts the labels and their style come from.
    cache.fonts.clear();
    cache.skin = None;
    cache.fdf = None;
    cache.pending_fdf = None;
    cache.preview = default();
    cache.fdf_failed = false;
    cache.strings = None;
    cache.templates = None;
    cache.main_menu = None;
    cache.native_loaded = false;
    let install = glue.install.clone();
    glue.reset(install);
    // The control layer is rebuilt from the new frame definitions by
    // `build_control_layer` once its root is empty.
    for (_, children) in &controls {
        for child in children.into_iter().flatten() {
            commands.entity(*child).despawn();
        }
    }
    // The logo rebuilds once its entity is gone: `initialize_menu_logo` re-runs
    // on an empty set.
    for entity in &logos {
        commands.entity(entity).despawn();
    }
    // The scene owns both entities and a resource, so clear them here rather than
    // leaving it to a later system's own staleness rule. `addon` is deliberately
    // left alone so `initialize_menu_scene` does not despawn them a second time;
    // clearing `finished` is what makes it rebuild.
    for entity in &scene_entities {
        commands.entity(entity).despawn();
    }
    crate::menu_sprites::cancel_event_sounds();
    commands.remove_resource::<crate::mainmenu_scene::MainMenuScene>();
    commands.remove_resource::<crate::menu_sprites::MenuPanels>();
    scene.finished = false;
    info!(
        "Asset store changed (revision {}): re-reading the menu art and labels",
        revision.0
    );
}

/// The original default CSpriteFrame projection adds vertices to LEFT/BOTTOM.
/// See the executable trace in docs/re-notes/glue-coordinate-runtime.md.
fn initialize_menu_logo(
    mut commands: Commands,
    launcher: Res<Launcher>,
    layers: Query<Entity, With<LogoLayer>>,
    logos: Query<Entity, With<crate::menu_panel::MenuLogo>>,
    mut images: ResMut<Assets<Image>>,
    mut entrance: ResMut<crate::menu_panel::LogoEntrance>,
) {
    let Ok(layer) = layers.single() else {
        return;
    };
    if !logos.is_empty() {
        return;
    }
    let install = selected_install(&launcher);
    let inputs = || -> Result<_, String> {
        let skin = crate::mainmenu::art_bytes(install.as_deref(), crate::mainmenu::SKIN_TABLE)
            .ok_or_else(|| "missing logo skin table".to_string())?;
        let skin = std::str::from_utf8(&skin).map_err(|e| format!("logo skin table: {e}"))?;
        let skin = crate::menu_skin::SkinTable::parse(skin).map_err(|e| e.to_string())?;
        let fdf = crate::mainmenu::art_bytes(install.as_deref(), crate::mainmenu::MAIN_MENU_FDF)
            .ok_or_else(|| "missing logo MainMenu FDF".to_string())?;
        let fdf = std::str::from_utf8(&fdf).map_err(|e| format!("logo MainMenu FDF: {e}"))?;
        let fdf = crate::fdf::Fdf::parse(fdf).map_err(|e| e.to_string())?;
        let anchor = crate::menu_panel::logo_anchor(&fdf).map_err(|e| e.to_string())?;
        let assets = crate::menu_panel::load_logo(
            install.as_deref(),
            &skin,
            launcher.mode.addon == Addon::Tft,
        )?;
        Ok((assets, anchor))
    };
    let (assets, anchor) = match inputs() {
        Ok(inputs) => inputs,
        Err(error) => {
            warn!("Original menu logo: {error}");
            return;
        }
    };
    let data = assets.data;
    if data.sequence_alpha("Death", 0.0).is_none() {
        warn!(
            "Original menu logo {:?}: authored exit alpha is unavailable",
            assets.model_path
        );
    }
    if !data.planar {
        warn!(
            "Original menu logo {:?}: unsupported nonplanar geometry",
            assets.model_path
        );
        return;
    }
    let texture = match pcx_gfx::load_image(&assets.texture, &data.texture) {
        Ok(texture) => texture,
        Err(error) => {
            warn!("Original menu logo texture: {error}");
            return;
        }
    };
    // Keep the existing quad projection; the FDF now supplies its anchor.
    let left = anchor.0 + data.quad.0;
    let top = data.quad_height() - anchor.1 - data.quad.3;
    let node = Node {
        width: Val::Vw(data.quad_width() / crate::mainmenu::FRAME_W * 100.0),
        height: Val::Vh(data.quad_height() / crate::mainmenu::FRAME_H * 100.0),
        margin: UiRect {
            left: Val::Vw(left / crate::mainmenu::FRAME_W * 100.0),
            top: Val::Vh(top / crate::mainmenu::FRAME_H * 100.0),
            ..default()
        },
        flex_shrink: 0.0,
        ..default()
    };
    let mut image = ImageNode::new(images.add(crate::menu_composition::image(&texture)));
    image.color = Color::srgba(1.0, 1.0, 1.0, 0.0);
    let entity = commands
        .spawn((node, image, crate::menu_panel::MenuLogo, Pickable::IGNORE))
        .id();
    commands.entity(layer).add_child(entity);
    entrance.elapsed_ms = 0.0;
    entrance.data = Some(data);
    info!(
        "Original menu logo {:?}: authored Birth and FDF anchor",
        assets.model_path
    );
}

#[derive(SystemParam)]
struct SceneAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<MenuMaterial>>,
    particle_materials: ResMut<'w, Assets<crate::mainmenu_scene::ParticleMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}

fn show_logo_for_screen(
    cache: Res<MenuArtCache>,
    mut entrance: ResMut<crate::menu_panel::LogoEntrance>,
    mut layers: Query<&mut Visibility, With<LogoLayer>>,
) {
    let defined = cache.fdf.as_ref().is_some_and(|fdf| {
        fdf.frame(crate::menu_panel::LOGO_FRAME)
            .is_some_and(|frame| frame.kind == "SPRITE")
    });
    let desired = if defined {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    for mut visibility in &mut layers {
        if *visibility != desired {
            if desired == Visibility::Inherited {
                entrance.elapsed_ms = 0.0;
            }
            *visibility = desired;
        }
    }
}

fn sync_control_transition(
    navigation: Res<crate::menu_screens::Navigation>,
    panels: Option<Res<crate::menu_sprites::MenuPanels>>,
    mut roots: Query<&mut Visibility, With<ControlRoot>>,
) {
    // shortcut: source phase boundaries hide detached controls; native control fade timing remains open.
    let visible = panels.is_none_or(|panels| panels.controls_visible(navigation.screen));
    for mut visibility in &mut roots {
        *visibility = if visible {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
    }
}

fn position_menu_logo(
    cache: Res<MenuArtCache>,
    entrance: Res<crate::menu_panel::LogoEntrance>,
    mut logos: Query<(&mut Node, &mut Visibility), With<crate::menu_panel::MenuLogo>>,
    mut reported: Local<Option<String>>,
) {
    let (Some(fdf), Some(data)) = (cache.fdf.as_ref(), entrance.data.as_ref()) else {
        return;
    };
    if fdf.frame(crate::menu_panel::LOGO_FRAME).is_none() {
        return;
    }
    match crate::menu_panel::logo_rect(fdf, data) {
        Ok(rect) => {
            *reported = None;
            for (mut node, mut visibility) in &mut logos {
                node.position_type = PositionType::Absolute;
                node.margin = UiRect::ZERO;
                node.left = Val::Percent(rect.left / crate::mainmenu::FRAME_W * 100.0);
                node.top = Val::Percent(
                    (crate::mainmenu::FRAME_H - rect.top()) / crate::mainmenu::FRAME_H * 100.0,
                );
                node.width = Val::Percent(rect.width / crate::mainmenu::FRAME_W * 100.0);
                node.height = Val::Percent(rect.height / crate::mainmenu::FRAME_H * 100.0);
                *visibility = Visibility::Inherited;
            }
        }
        Err(error) => {
            let message = error.to_string();
            if reported.as_ref() != Some(&message) {
                warn!("Original menu logo placement: {message}");
                *reported = Some(message);
            }
            for (_, mut visibility) in &mut logos {
                *visibility = Visibility::Hidden;
            }
        }
    }
}

#[derive(SystemParam)]
struct SceneNavigation<'w> {
    navigation: ResMut<'w, crate::menu_screens::Navigation>,
    #[cfg(not(target_arch = "wasm32"))]
    chapters: Option<Res<'w, crate::native_campaign::Chapters>>,
    #[cfg(not(target_arch = "wasm32"))]
    campaign_state: Option<Res<'w, crate::native_campaign::CampaignMenuState>>,
}

fn initialize_menu_scene(
    mut commands: Commands,
    mut state: ResMut<SceneLoad>,
    assets: SceneAssets,
    launcher: Res<Launcher>,
    menu: Query<Entity, With<MenuLayer>>,
    scene_entities: Query<Entity, With<crate::mainmenu_scene::MainMenuSceneEntity>>,
    navigation: SceneNavigation,
) {
    let SceneNavigation {
        mut navigation,
        #[cfg(not(target_arch = "wasm32"))]
        chapters,
        #[cfg(not(target_arch = "wasm32"))]
        campaign_state,
    } = navigation;
    let SceneAssets {
        mut meshes,
        mut materials,
        mut particle_materials,
        mut images,
    } = assets;
    if menu.is_empty() {
        return;
    }
    let addon_changed = state.addon != Some(launcher.mode.addon);
    if addon_changed && state.addon.is_some() {
        crate::menu_sprites::cancel_event_sounds();
        navigation.reset_panels();
    }
    let owner = if navigation.screen == crate::menu_screens::Screen::Campaign {
        #[cfg(not(target_arch = "wasm32"))]
        let selected = campaign_state
            .as_ref()
            .and_then(|state| state.selected_campaign)
            .unwrap_or(0);
        #[cfg(target_arch = "wasm32")]
        let selected = 0;
        BackdropOwner::Campaign(selected)
    } else {
        BackdropOwner::Glue
    };
    if addon_changed || state.owner != Some(owner) {
        crate::menu_sprites::cancel_event_sounds();
        for entity in &scene_entities {
            commands.entity(entity).despawn();
        }
        commands.remove_resource::<crate::mainmenu_scene::MainMenuScene>();
        commands.remove_resource::<crate::menu_sprites::MenuPanels>();
        state.addon = Some(launcher.mode.addon);
        state.owner = Some(owner);
        state.finished = false;
    }
    if state.finished {
        return;
    }
    let install = selected_install(&launcher);
    #[cfg(target_arch = "wasm32")]
    if matches!(owner, BackdropOwner::Campaign(_)) {
        state.finished = true;
        navigation.notice = "Campaign background is unavailable for this source selection.".into();
        return;
    }
    #[cfg(target_arch = "wasm32")]
    let campaign: Option<(&str, Option<&str>, Option<crate::menu_fog::MenuFog>)> = None;
    #[cfg(not(target_arch = "wasm32"))]
    let campaign = match owner {
        BackdropOwner::Glue => None,
        BackdropOwner::Campaign(selected) => {
            let Some(campaign) = chapters
                .as_ref()
                .and_then(|chapters| chapters.campaigns.get(selected))
            else {
                state.finished = chapters.as_ref().is_some_and(|chapters| {
                    chapters.error.is_some() || !chapters.campaigns.is_empty()
                });
                navigation.notice = chapters
                    .as_ref()
                    .and_then(|chapters| chapters.error.as_ref())
                    .map_or_else(
                        || "Campaign background is unavailable for this source selection.".into(),
                        |error| format!("Campaign background unavailable: {error}"),
                    );
                return;
            };
            Some((
                campaign.key.as_str(),
                campaign.background.as_deref(),
                campaign.fog,
            ))
        }
    };
    let (_, served, directory) =
        crate::mainmenu_scene::scene_source(launcher.mode.addon == Addon::Tft);
    let source = crate::mainmenu::art_bytes(install.as_deref(), crate::mainmenu::SKIN_TABLE)
        .ok_or_else(|| "background skin table unavailable".to_string())
        .and_then(|bytes| String::from_utf8(bytes).map_err(|e| e.to_string()))
        .and_then(|text| crate::menu_skin::SkinTable::parse(&text).map_err(|e| e.to_string()))
        .and_then(|skin| {
            if let Some(campaign) = campaign {
                let key = campaign
                    .1
                    .ok_or_else(|| format!("campaign {}: missing Background", campaign.0))?;
                let key = format!("{key}_V{}", u32::from(launcher.mode.addon == Addon::Tft));
                skin.unique_file(&key)
                    .map(|binding| pcx_mdl::binary_model_path(&binding.file))
                    .map_err(|error| error.to_string())
            } else {
                crate::mainmenu_scene::skin_scene_source(&skin, launcher.mode.addon == Addon::Tft)
                    .map_err(|e| e.to_string())
            }
        });
    let source = match source {
        Ok(path) => path,
        Err(error) => {
            state.finished = true;
            warn!("Original menu background: {error}");
            navigation.notice = format!("Menu background unavailable: {error}");
            return;
        }
    };
    let directory = if campaign.is_some() {
        "campaign-scene"
    } else {
        directory
    };
    let bytes = crate::mainmenu::art_bytes_named(install.as_deref(), &source, served);
    let Some(bytes) = bytes else {
        #[cfg(not(target_arch = "wasm32"))]
        {
            state.finished = true;
            warn!("Original menu background unavailable in the configured installation");
        }
        return;
    };
    #[cfg(target_arch = "wasm32")]
    if crate::mainmenu_scene::texture_served_names_in(&bytes, directory)
        .iter()
        .any(|name| crate::browser::stored_bytes(name).is_none())
    {
        return;
    }
    let fog = if let Some(campaign) = campaign {
        let Some(fog) = campaign.2 else {
            state.finished = true;
            navigation.notice = format!(
                "Campaign background {} has no admitted fog settings.",
                campaign.0
            );
            return;
        };
        fog
    } else {
        let fog_path = crate::mainmenu::MENU_FOG_CONFIG;
        let Some(fog_bytes) = crate::mainmenu::art_bytes(install.as_deref(), fog_path) else {
            #[cfg(not(target_arch = "wasm32"))]
            {
                state.finished = true;
                warn!(
                    "Original menu background: {fog_path} unavailable in {:?}",
                    install
                );
            }
            return;
        };
        let fog = std::str::from_utf8(&fog_bytes)
            .map_err(|e| e.to_string())
            .and_then(|text| crate::menu_skin::SkinTable::parse(text).map_err(|e| e.to_string()))
            .and_then(|table| {
                crate::menu_fog::MenuFog::checked(
                    &table,
                    usize::from(launcher.mode.addon == Addon::Tft),
                )
            });
        match fog {
            Ok(fog) => fog,
            Err(error) => {
                state.finished = true;
                warn!("Original menu background: {fog_path}: {error}");
                return;
            }
        }
    };
    state.finished = true;
    let background = crate::menu_lighting::parameters(install.as_deref()).and_then(|lighting| {
        info!(source = %lighting.origin.source, "Original menu lighting: source-bound uncapped D3D9 profile");
        let textures = crate::mainmenu_scene::load_textures_in(install.as_deref(), &bytes, directory);
        let scene_context = format!(
            "edition={:?}; install={:?}; member={}; desktop-first/browser-store-fallback",
            launcher.mode.addon, install, source
        );
        let info = crate::mainmenu_scene::spawn(
            &mut commands,
            crate::mainmenu_scene::GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            &mut particle_materials,
            &scene_context,
            &bytes,
            &textures,
            (fog, lighting, if campaign.is_some() { crate::mainmenu_scene::Entrance::Birth } else { crate::mainmenu_scene::Entrance::Idle }),
        ).map_err(|error| error.to_string())?;
        info!(
                "Original menu background: {} geosets, {} textures, {} ms {}; missing {:?}; PRE2 {} emitters, gap {:?}",
                info.geosets,
                textures.len(),
                info.duration_ms,
                info.sequence,
                info.missing_textures,
                info.particle_emitters,
                info.particle_gap
            );
        Ok(())
    });
    if let Err(error) = background {
        warn!("Original menu background: {error}");
        navigation.notice = "Menu background unavailable for these source files.".into();
    }

    if campaign.is_some() {
        return;
    }

    // The skin keys' `_V%d` is the edition: 0 Reign of Chaos, 1 The Frozen Throne.
    let edition = u32::from(launcher.mode.addon == Addon::Tft);
    let panels = crate::menu_sprites::load(install.as_deref(), edition).and_then(|sources| {
        crate::menu_sprites::spawn(
            &mut commands,
            crate::mainmenu_scene::GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            install.as_deref(),
            sources,
            navigation.screen,
        )
    });
    match panels {
        Ok(count) => {
            info!(initial = ?navigation.screen, "Original menu panels: {count} sprite layers")
        }
        Err(error) => warn!("Original menu panels: {error}"),
    }
}

fn synchronize_window_camera_size(
    windows: Query<(Entity, &Window), With<bevy::window::PrimaryWindow>>,
    mut observed: Local<Option<(Entity, UVec2)>>,
    mut resized: MessageWriter<bevy::window::WindowResized>,
) {
    let Ok((entity, window)) = windows.single() else {
        *observed = None;
        return;
    };
    let current = (
        entity,
        UVec2::new(window.physical_width(), window.physical_height()),
    );
    if observed.as_ref() == Some(&current) {
        return;
    }
    *observed = Some(current);
    // Programmatic Window changes precede Winit's resize acknowledgement. Give
    // every camera sharing this target the same dimensions before extraction.
    resized.write(bevy::window::WindowResized {
        window: entity,
        width: window.width(),
        height: window.height(),
    });
}

type LetterboxCameraFilter = (
    With<MenuLetterbox>,
    Without<crate::mainmenu_scene::MainMenuSceneCamera>,
    Without<bevy::ui::IsDefaultUiCamera>,
);

type MenuUiCameraFilter = (
    With<bevy::ui::IsDefaultUiCamera>,
    Without<crate::mainmenu_scene::MainMenuSceneCamera>,
);

#[derive(SystemParam)]
struct MenuUiCameraState<'w, 's> {
    commands: Commands<'w, 's>,
    campaign: Option<Res<'w, peacecraft3::campaign_camera::CampaignCamera>>,
    route: Option<Res<'w, crate::campaign_in_game_options::InGameOptionsRoute>>,
    menu_nodes:
        Query<'w, 's, (Entity, &'static mut Node, Option<&'static GlobalZIndex>), With<MenuLayer>>,
    cameras:
        Query<'w, 's, (Entity, &'static mut Camera, Has<MenuColourCamera>), MenuUiCameraFilter>,
}

/// The authored 4:3 frame's pixel box in a window of `full` pixels.
///
/// `None` for a zero-size (minimized) drawable: inventing a 1×1 viewport
/// there would resize the camera to a bogus frame instead of keeping the
/// last valid one until the window is restored.
pub(crate) fn frame_viewport(full: UVec2) -> Option<bevy::camera::Viewport> {
    if full.min_element() == 0 {
        return None;
    }
    // Classic square/5:4 displays use the original direct conversion.
    // Portrait browser windows contain the authored UI to keep it usable.
    let (width, height) = if full.x >= full.y && u64::from(full.x) * 3 <= u64::from(full.y) * 4 {
        (full.x, full.y)
    } else {
        let height = full.y.min((full.x as u64 * 3 / 4) as u32);
        (full.x.min((height as u64 * 4 / 3) as u32), height)
    };
    Some(bevy::camera::Viewport {
        physical_position: (full.saturating_sub(UVec2::new(width, height))) / 2,
        physical_size: UVec2::new(width, height),
        ..default()
    })
}

/// The launcher's panel and the keyboard focus on its controls.
#[derive(bevy::ecs::system::SystemParam)]
struct LauncherView<'w, 's> {
    panels: Query<'w, 's, &'static mut Visibility, With<LauncherPanel>>,
    focus: Option<ResMut<'w, bevy::input_focus::InputFocus>>,
    controls: Query<'w, 's, (), With<LauncherControl>>,
}

impl LauncherView<'_, '_> {
    fn show(&mut self, shown: bool) {
        for mut visibility in &mut self.panels {
            visibility.set_if_neq(if shown {
                Visibility::Visible
            } else {
                Visibility::Hidden
            });
        }
        // Key presses go to the focused control even while it is hidden, so a
        // hidden launcher must not keep the focus.
        if !shown
            && let Some(focus) = &mut self.focus
            && focus
                .get()
                .is_some_and(|entity| self.controls.contains(entity))
        {
            focus.clear();
        }
    }
}

fn show_menu_or_launcher(
    intro: Res<crate::intro::Intro>,
    windows: Query<&Window>,
    menu: Query<Entity, With<MenuLayer>>,
    mut launcher: LauncherView,
    mut cameras: Query<&mut Camera, With<crate::mainmenu_scene::MainMenuSceneCamera>>,
    ui: MenuUiCameraState,
    mut letterboxes: Query<&mut Camera, LetterboxCameraFilter>,
) {
    let MenuUiCameraState {
        mut commands,
        campaign,
        route,
        mut menu_nodes,
        cameras: mut ui_cameras,
    } = ui;
    let playing = campaign.as_ref().is_some_and(|camera| camera.active());
    let show_options =
        crate::campaign_in_game_options::active(route.as_deref(), campaign.as_deref());
    // An inactive UI camera alone does not remove its nodes from picking.
    for (entity, mut node, z) in &mut menu_nodes {
        let display = if playing && !show_options {
            Display::None
        } else {
            Display::Grid
        };
        if node.display != display {
            node.display = display;
        }
        if show_options && z.map(|g| g.0) != Some(10) {
            commands.entity(entity).insert(GlobalZIndex(10));
        } else if !show_options && z.is_some() {
            commands.entity(entity).remove::<GlobalZIndex>();
        }
    }
    // The original CFrame renderer has a centered 4:3 branch. Its main-menu
    // live flags are unmeasured; keep the authored extent without stretching.
    let viewport = if !menu.is_empty() {
        windows.single().ok().and_then(|window| {
            frame_viewport(UVec2::new(
                window.physical_width(),
                window.physical_height(),
            ))
        })
    } else {
        None
    };
    launcher.show(menu.is_empty() && !intro.playing() && !playing);
    for mut camera in &mut cameras {
        // Original runtime widescreen captures are a centered 4:3 picture with black
        // side bars, and that content box matches `viewport` above. The scene
        // camera uses the same rectangle so its logical frustum is not
        // stretched across the bars. Square and 5:4 clients still take the
        // full window through the direct-conversion branch.
        let desired = viewport
            .as_ref()
            .map(|v| (v.physical_position, v.physical_size));
        if camera
            .viewport
            .as_ref()
            .map(|v| (v.physical_position, v.physical_size))
            != desired
        {
            camera.viewport = viewport.clone();
        }
        let active = !menu.is_empty() && !playing;
        if camera.is_active != active {
            camera.is_active = active;
        }
    }
    for mut camera in &mut letterboxes {
        let active = !menu.is_empty() && !playing;
        if camera.is_active != active {
            camera.is_active = active;
        }
    }
    // Without an active scene camera, UI must clear the previous screen itself.
    let clear = if show_options || (!menu.is_empty() && !cameras.is_empty()) {
        bevy::camera::ClearColorConfig::None
    } else {
        bevy::camera::ClearColorConfig::Custom(BG_APP)
    };
    for (entity, mut camera, working) in &mut ui_cameras {
        let active = !playing || show_options;
        if camera.is_active != active {
            camera.is_active = active;
        }
        // The in-game Options panel draws over the gameplay HUD, whose camera
        // owns `CAMPAIGN_UI_CAMERA_ORDER`; equal orders are ambiguous.
        let order = if show_options {
            peacecraft3::campaign_presentation::CAMPAIGN_UI_CAMERA_ORDER + 1
        } else {
            MENU_UI_CAMERA_ORDER
        };
        if camera.order != order {
            camera.order = order;
        }
        if !menu.is_empty() && !working {
            commands.entity(entity).insert(MenuColourCamera);
        } else if menu.is_empty() && working {
            commands
                .entity(entity)
                .remove::<(MenuColourCamera, bevy::camera::CompositingSpace)>();
        }
        if camera
            .viewport
            .as_ref()
            .map(|v| (v.physical_position, v.physical_size))
            != viewport
                .as_ref()
                .map(|v| (v.physical_position, v.physical_size))
        {
            camera.viewport = viewport.clone();
        }
        let matches = match (camera.clear_color, clear) {
            (bevy::camera::ClearColorConfig::None, bevy::camera::ClearColorConfig::None) => true,
            (
                bevy::camera::ClearColorConfig::Custom(a),
                bevy::camera::ClearColorConfig::Custom(b),
            ) => a == b,
            _ => false,
        };
        if !matches {
            camera.clear_color = clear;
        }
    }
}

fn menu_is_visible(
    menu: Query<Entity, With<MenuLayer>>,
    camera: Option<Res<peacecraft3::campaign_camera::CampaignCamera>>,
) -> bool {
    !menu.is_empty() && !camera.as_ref().is_some_and(|camera| camera.active())
}

pub(crate) fn campaign_is_hidden(
    camera: Option<Res<peacecraft3::campaign_camera::CampaignCamera>>,
) -> bool {
    !camera.as_ref().is_some_and(|camera| camera.active())
}

pub(crate) fn menu_actions_allowed(
    camera: Option<Res<peacecraft3::campaign_camera::CampaignCamera>>,
    route: Option<Res<crate::campaign_in_game_options::InGameOptionsRoute>>,
) -> bool {
    !camera.as_deref().is_some_and(|c| c.active())
        || crate::campaign_in_game_options::active(route.as_deref(), camera.as_deref())
}

/// The imported menu's frame and text sources.
#[derive(Resource, Default)]
pub(crate) struct MenuArtCache {
    /// One handle per authored face.
    fonts: std::collections::HashMap<String, Handle<Font>>,
    /// `UI\war3skins.txt`, the face -> file binding's source.
    skin: Option<String>,
    /// Faces and labels whose problem has already been reported.
    problems: std::collections::HashSet<String>,
    /// The parsed frame definitions. `None` until **both** FDFs have been read
    /// and parsed, so a partially-arrived pair is never cached as complete.
    pub(crate) fdf: Option<crate::fdf::Fdf>,
    /// Fully admitted target; displayed sources remain untouched during Death.
    pending_fdf: Option<(
        crate::menu_screens::Screen,
        crate::fdf::Fdf,
        String,
        std::sync::Arc<crate::menu_settings::preview::Snapshot>,
        String,
    )>,
    /// Display-only snapshot published with its admitted FDF candidate.
    preview: std::sync::Arc<crate::menu_settings::preview::Snapshot>,
    /// Set when an FDF that *is* present fails to read or parse, or the control
    /// layer cannot be derived from it; reported once rather than every frame.
    fdf_failed: bool,
    /// `GlobalStrings.fdf`, the labels' source.
    pub(crate) strings: Option<String>,
    /// `StandardTemplates.fdf`, the label style's source.
    templates: Option<String>,
    /// `MainMenu.fdf`, whose text frames carry per-entry style records.
    main_menu: Option<String>,
    screen: crate::menu_screens::Screen,
    /// The asset-store generation this cache was filled from.
    revision: u32,
    native_loaded: bool,
    install: Option<std::path::PathBuf>,
    selection: Option<String>,
}

/// Reads a text asset once it is available.
fn cached_text(slot: &mut Option<String>, install: Option<&std::path::Path>, path: &str) {
    if slot.is_none()
        && let Some(bytes) = crate::mainmenu::art_bytes(install, path)
    {
        *slot = std::str::from_utf8(&bytes).ok().map(str::to_string);
    }
}

/// Limits packed/decoded definitions before extraction, not after allocation.
fn read_screen_bytes(
    install: Option<&std::path::Path>,
    path: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let install = install.ok_or_else(|| format!("{path}: no selected installation"))?;
        let mut set = pcx_mpq::MpqSet::open_wc3(install).map_err(|e| format!("{path}: {e}"))?;
        let (_, block) = set.locate(path).ok_or_else(|| format!("missing {path}"))?;
        if block.compressed_size as u64 > max_bytes as u64
            || block.file_size as u64 > max_bytes as u64
        {
            return Err(format!("{path}: screen input byte bound exceeded"));
        }
        set.extract(path).map_err(|e| format!("{path}: {e}"))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = install;
        crate::browser::screen_bytes(path, max_bytes)?.ok_or_else(|| format!("missing {path}"))
    }
}

/// Shared include traversal for displayed and candidate screens.
fn parse_screen_fdf(
    install: Option<&std::path::Path>,
    screen: crate::menu_screens::Screen,
    templates: &str,
    menu: &str,
) -> Result<crate::fdf::Fdf, crate::fdf::FdfError> {
    let initial = menu
        .len()
        .checked_add(templates.len())
        .filter(|&n| n <= 8 * 1024 * 1024)
        .ok_or_else(|| {
            crate::fdf::FdfError::UnknownFrame("screen definition size limit exceeded".into())
        })?;
    let mut f = crate::fdf::Fdf::parse(templates)?;
    let mut loaded = std::collections::HashSet::from([
        crate::mainmenu::STANDARD_TEMPLATES_FDF.to_ascii_lowercase(),
        screen.file().to_ascii_lowercase(),
    ]);
    let mut pending = crate::menu_screens::includes(menu);
    let mut sources = Vec::new();
    let mut total = initial;
    while let Some(path) = pending.pop() {
        if !loaded.insert(path.to_ascii_lowercase()) {
            continue;
        }
        if loaded.len() > 64 {
            return Err(crate::fdf::FdfError::Unsupported {
                frame: path,
                property: "IncludeFile",
                value: "include count limit exceeded".into(),
            });
        }
        let bytes = read_screen_bytes(install, &path, 8 * 1024 * 1024 - total)
            .map_err(crate::fdf::FdfError::UnknownFrame)?;
        total = total
            .checked_add(bytes.len())
            .ok_or_else(|| crate::fdf::FdfError::UnknownFrame("include size overflow".into()))?;
        if total > 8 * 1024 * 1024 {
            return Err(crate::fdf::FdfError::UnknownFrame(
                "screen definition size limit exceeded".into(),
            ));
        }
        let text = String::from_utf8(bytes)
            .map_err(|_| crate::fdf::FdfError::UnknownFrame(format!("non UTF-8 include {path}")))?;
        pending.extend(crate::menu_screens::includes(&text));
        sources.push(text);
    }
    for source in sources.iter().rev() {
        f.parse_into(source)?;
    }
    f.parse_into(menu)?;
    crate::menu_screens::prime_text_sizes(&mut f);
    Ok(f)
}

pub(crate) fn read_screen_fdf(
    install: Option<&std::path::Path>,
    screen: crate::menu_screens::Screen,
) -> Result<(crate::fdf::Fdf, String), String> {
    let read = |path: &str, remaining| -> Result<String, String> {
        String::from_utf8(read_screen_bytes(install, path, remaining)?)
            .map_err(|e| format!("{path}: {e}"))
    };
    let templates = read(crate::mainmenu::STANDARD_TEMPLATES_FDF, 8 * 1024 * 1024)?;
    let menu = read(screen.file(), 8 * 1024 * 1024 - templates.len())?;
    let fdf = parse_screen_fdf(install, screen, &templates, &menu)
        .map_err(|e| format!("{}: {e}", screen.file()))?;
    Ok((fdf, menu))
}

/// Reads the imported menu's frame definitions, strings and skin table.
///
/// Deferred rather than done at spawn because a browser only has what the page
/// fetched, a moment later; running every frame and doing nothing until the
/// bytes exist means one code path serves both.
fn apply_menu_art(
    mut commands: Commands,
    logos: Query<Entity, With<crate::menu_panel::MenuLogo>>,
    mut entrance: ResMut<crate::menu_panel::LogoEntrance>,
    launcher: Res<Launcher>,
    mut cache: ResMut<MenuArtCache>,
    mut glue: ResMut<crate::glue_menu::GlueImages>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
) {
    let selection = format!("{}:{:?}", launcher.source, launcher.mode);
    if cache.selection.as_ref() != Some(&selection) {
        // The logo belongs to the same source selection as the controls.
        for entity in &logos {
            commands.entity(entity).despawn();
        }
        *entrance = default();
        navigation.built = None;
        cache.pending_fdf = None;
        cache.preview = default();
        let install = selected_install(&launcher);
        if cache.install != install || glue.install != install {
            *cache = MenuArtCache {
                revision: cache.revision,
                install: install.clone(),
                ..default()
            };
            glue.reset(install);
        }
        cache.selection = Some(selection);
    }
    let cache = &mut *cache;
    if cache.screen != navigation.screen {
        cache.screen = navigation.screen;
        cache.main_menu = None;
        cache.fdf = None;
        cache.fdf_failed = false;
        cache.native_loaded = false;
    }
    let install = cache.install.clone();
    let install = install.as_deref();
    // The desktop install is read once; the browser store fills asynchronously.
    if !cache.native_loaded || cfg!(target_arch = "wasm32") {
        cached_text(&mut cache.skin, install, crate::mainmenu::SKIN_TABLE);
        cached_text(&mut cache.main_menu, install, cache.screen.file());
        if cache.main_menu.is_none() && cache.screen != crate::menu_screens::Screen::Main {
            navigation.notice = format!(
                "Menu definition unavailable: {}. Import the corresponding game files, or press Escape to return.",
                cache.screen.file()
            );
        }
        cached_text(
            &mut cache.strings,
            install,
            crate::mainmenu::GLOBAL_STRINGS_FDF,
        );
        if navigation.difficulty_labels.is_none()
            && let Some(strings) = cache.strings.as_deref()
        {
            navigation.difficulty_labels = crate::menu_settings::load_difficulty_labels(strings);
        }
        cached_text(
            &mut cache.templates,
            install,
            crate::mainmenu::STANDARD_TEMPLATES_FDF,
        );
        // Templates first, so a menu override wins.
        if cache.fdf.is_none()
            && !cache.fdf_failed
            && let (Some(templates), Some(menu)) = (&cache.templates, &cache.main_menu)
        {
            match parse_screen_fdf(install, cache.screen, templates, menu) {
                Ok(fdf) => {
                    cache.fdf = Some(fdf);
                }
                Err(e) => {
                    warn!("menu frame definitions unusable: {e}");
                    cache.fdf_failed = true;
                }
            }
        }
        cache.native_loaded = true;
    }
}

fn menu_source_key(launcher: &Launcher, revision: u32) -> String {
    format!("{}:{:?}:{revision}", launcher.source, launcher.mode)
}
fn prepare_options_preview(
    launcher: &Launcher,
    revision: u32,
    screen: crate::menu_screens::Screen,
    fdf: &crate::fdf::Fdf,
    strings: Option<&str>,
    current: &std::sync::Arc<crate::menu_settings::preview::Snapshot>,
) -> std::sync::Arc<crate::menu_settings::preview::Snapshot> {
    let key = menu_source_key(launcher, revision);
    if !matches!(screen, crate::menu_screens::Screen::Options(_)) || current.matches(&key) {
        return std::sync::Arc::clone(current);
    }
    // Prepare every retained disabled control once: tab changes reuse this snapshot.
    let controls = match crate::menu_settings::preview::widgets(fdf) {
        Ok(controls) => controls,
        Err(error) => {
            return std::sync::Arc::new(crate::menu_settings::preview::Snapshot::unavailable(
                key,
                &format!("Source widget preview could not be admitted: {error}"),
            ));
        }
    };
    let install = selected_install(launcher);
    std::sync::Arc::new(crate::menu_settings::source_preview(
        install.as_deref(),
        launcher.mode.addon == Addon::Tft,
        controls.iter().map(|(name, widget)| (*name, widget)),
        strings,
        key,
    ))
}

/// One admission edge before displayed owner/control mutation. Unsupported routes
/// retain their existing immediate behavior; no guessed phase family is mapped.
fn process_panel_navigation(
    mut navigation: ResMut<crate::menu_screens::Navigation>,
    mut cache: ResMut<MenuArtCache>,
    launcher: Res<Launcher>,
    mut panels: Option<ResMut<crate::menu_sprites::MenuPanels>>,
    mut commands: Commands,
    mut assets: FadeAssets,
) {
    let Some(target) = navigation.requested.take() else {
        if let Some(panels) = panels.as_mut()
            && let Err(reason) = panels.sync_category_plate(navigation.screen)
        {
            navigation.notice = format!("Menu animation unavailable: {reason}");
        }
        return;
    };
    let install = selected_install(&launcher);
    let result = (|| -> Result<_, String> {
        let (fdf, menu) = read_screen_fdf(install.as_deref(), target)?;
        let (items, _) = crate::glue_menu::control_items_for(
            &fdf,
            target.root(),
            (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
            |name| target.includes(&fdf, name),
        )
        .map_err(|e| format!("{}: {e}", target.file()))?;
        if items.is_empty() {
            return Err(format!("{}: empty target control layer", target.file()));
        }
        let candidate_key = menu_source_key(&launcher, cache.revision);
        let preview = prepare_options_preview(
            &launcher,
            cache.revision,
            target,
            &fdf,
            cache.strings.as_deref(),
            &cache.preview,
        );
        let cross_scene = matches!(
            (navigation.screen, target),
            (
                crate::menu_screens::Screen::SinglePlayer,
                crate::menu_screens::Screen::Campaign
            ) | (
                crate::menu_screens::Screen::Campaign,
                crate::menu_screens::Screen::SinglePlayer
            )
        );
        let fade = if cross_scene {
            let campaign_fdf = if target == crate::menu_screens::Screen::Campaign {
                &fdf
            } else {
                cache.fdf.as_ref().ok_or("missing displayed Campaign FDF")?
            };
            Some(crate::menu_fade::Prepared::read(
                install.as_deref(),
                campaign_fdf,
            )?)
        } else {
            None
        };
        let transition = if navigation.screen == crate::menu_screens::Screen::Campaign
            && target == crate::menu_screens::Screen::SinglePlayer
        {
            crate::menu_sprites::Transition::Incoming
        } else {
            match panels.as_mut() {
                Some(panels) => panels.request(
                    navigation.screen,
                    target,
                    install.as_deref(),
                    u32::from(launcher.mode.addon == Addon::Tft),
                )?,
                None => crate::menu_sprites::Transition::Unavailable(
                    "original menu panels are unavailable".into(),
                ),
            }
        };
        Ok((target, fdf, menu, preview, candidate_key, transition, fade))
    })();
    match result {
        Ok((target, fdf, menu, preview, candidate_key, transition, fade)) => {
            let fading = fade.is_some();
            if let Some(fade) = fade {
                match fade.spawn(
                    &mut commands,
                    crate::mainmenu_scene::GeosetAssets {
                        meshes: &mut assets.meshes,
                        materials: &mut assets.materials,
                        images: &mut assets.images,
                    },
                    target,
                    candidate_key.clone(),
                ) {
                    Ok(mut fade) => {
                        fade.wait_for_panels =
                            transition == crate::menu_sprites::Transition::Animated;
                        info!(?target, "Original menu fade: covering outgoing owner");
                        commands.insert_resource(fade);
                    }
                    Err(error) => {
                        navigation.notice = format!("Menu fade unavailable: {error}");
                        return;
                    }
                }
            }
            cache.pending_fdf = Some((target, fdf, menu, preview, candidate_key));
            match transition {
                crate::menu_sprites::Transition::Incoming => {
                    if !fading {
                        navigation.commit_panel_owner(target);
                    }
                    navigation.transition_active = fading;
                }
                crate::menu_sprites::Transition::Animated => {
                    navigation.transition_active = true;
                    navigation.notice.clear();
                }
                crate::menu_sprites::Transition::Unavailable(reason) => {
                    if !fading {
                        navigation.screen = target;
                    }
                    navigation.transition_active = fading;
                    navigation.notice = format!("Menu animation unavailable: {reason}");
                }
            }
        }
        Err(error) => {
            navigation.transition_active = false;
            navigation.notice = format!("Menu transition refused: {error}");
        }
    }
}

#[derive(SystemParam)]
struct FadeAssets<'w> {
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<MenuMaterial>>,
    images: ResMut<'w, Assets<Image>>,
}

#[derive(SystemParam)]
struct FadePresentation<'w, 's> {
    materials: ResMut<'w, Assets<MenuMaterial>>,
    visibility: Query<'w, 's, &'static mut Visibility>,
    entities: Query<'w, 's, Entity, With<crate::menu_fade::FadeEntity>>,
    panels: Option<Res<'w, crate::menu_sprites::MenuPanels>>,
    cache: ResMut<'w, MenuArtCache>,
    scene: Res<'w, SceneLoad>,
    launcher: Res<'w, Launcher>,
}

fn advance_menu_fade(
    mut commands: Commands,
    time: Res<Time<Real>>,
    fade: Option<ResMut<crate::menu_fade::Fade>>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
    mut presentation: FadePresentation,
) {
    let Some(mut fade) = fade else {
        return;
    };
    if fade.source_key != menu_source_key(&presentation.launcher, presentation.cache.revision) {
        for entity in &presentation.entities {
            commands.entity(entity).despawn();
        }
        commands.remove_resource::<crate::menu_fade::Fade>();
        presentation.cache.pending_fdf = None;
        navigation.transition_active = false;
        navigation.notice = "Menu transition cancelled: source selection changed.".into();
        return;
    }
    let outgoing_done = !fade.wait_for_panels
        || presentation
            .panels
            .as_ref()
            .is_none_or(|panels| panels.retired());
    let incoming_ready = presentation.scene.finished
        && presentation.cache.screen == fade.destination
        && navigation.screen == fade.destination;
    let (commit, finished) = fade.tick(time.delta(), outgoing_done, incoming_ready);
    fade.draw(&mut presentation.materials, &mut presentation.visibility);
    if commit {
        info!(target=?fade.destination, "Original menu fade: replacing owner at opaque endpoint");
        navigation.commit_panel_owner(fade.destination);
    }
    if finished {
        info!(target=?fade.destination, "Original menu fade: reveal complete");
        for entity in &presentation.entities {
            commands.entity(entity).despawn();
        }
        commands.remove_resource::<crate::menu_fade::Fade>();
        navigation.transition_active = presentation
            .panels
            .as_ref()
            .is_some_and(|panels| panels.transition_active());
    }
}

struct EditBoxLabel {
    frame: String,
    text: String,
    style: crate::menu_text::TextStyle,
    font_bytes: Vec<u8>,
    border_pct: f32,
}

fn parse_port_default(raw: &[u8]) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 5 || !raw.iter().all(u8::is_ascii_digit) {
        return Err(format!(
            "netgameport: fallback {:?} outside 1..=5 ASCII digits",
            String::from_utf8_lossy(raw)
        ));
    }
    Ok(String::from_utf8(raw.to_vec()).expect("verified ASCII digits"))
}

fn load_editbox_labels(
    fdf: &crate::fdf::Fdf,
    items: &[crate::glue_menu::Item],
    install: Option<&std::path::Path>,
) -> Vec<EditBoxLabel> {
    let mut labels = Vec::new();
    for item in items {
        if item.frame != "GamePortEditBox"
            || !matches!(item.kind, crate::glue_menu::Kind::EditBox(_))
        {
            continue;
        }
        let result = (|| -> Result<EditBoxLabel, String> {
            let text = crate::menu_lighting::with_client_image(install, |source, image| {
                let origin = pcx_play::scripts::AssetIdentity {
                    source: source.into(),
                    edition: "selected menu client".into(),
                    version: "reviewed Legacy 1.29.2.9231 gameplay options profile".into(),
                };
                let defaults = pcx_play::options_defaults::Defaults::discover(
                    image,
                    origin,
                    crate::campaign_game_input::DISCOVERY,
                )
                .map_err(|e| e.to_string())?;
                let raw = defaults
                    .get("netgameport")
                    .ok_or("netgameport: source preference missing")?
                    .fallback;
                parse_port_default(raw)
            })?;
            let style = crate::menu_text::render_style(fdf, "StandardEditBoxTextTemplate")?;
            let border = match fdf
                .numbers(&item.frame, "EditBorderSize")
                .map_err(|e| e.to_string())?
                .as_deref()
            {
                Some([v]) if v.is_finite() && *v >= 0.0 => *v,
                Some(other) => {
                    return Err(format!("{}: invalid EditBorderSize {other:?}", item.frame));
                }
                None => 0.0,
            };
            let border_pct = if item.rect.width.is_finite() && item.rect.width > 0.0 {
                (border / item.rect.width * 100.0).clamp(0.0, 45.0)
            } else {
                0.0
            };
            let skin_bytes = crate::mainmenu::art_bytes(install, crate::mainmenu::SKIN_TABLE)
                .ok_or("War3Skins.txt unavailable for edit box font")?;
            let skin = std::str::from_utf8(&skin_bytes).map_err(|e| e.to_string())?;
            let binding =
                crate::mainmenu::menu_font_file(skin, &style.font).map_err(|e| e.to_string())?;
            let served = crate::mainmenu::served_font_name(&binding.file)
                .ok_or("edit box font name unavailable")?;
            let font_bytes = crate::mainmenu::art_bytes_named(install, &binding.file, &served)
                .ok_or_else(|| format!("{}: edit box font unavailable", binding.file))?;
            Ok(EditBoxLabel {
                frame: item.frame.clone(),
                text,
                style,
                font_bytes,
                border_pct,
            })
        })();
        match result {
            Ok(label) => labels.push(label),
            Err(error) => warn!("Edit box {}: {error}", item.frame),
        }
    }
    labels
}

fn attach_editbox_label(world: &mut World, root: Entity, label: EditBoxLabel) {
    let target = world.get::<Children>(root).and_then(|children| {
        children.iter().find(|child| {
            world
                .get::<Name>(*child)
                .is_some_and(|name| name.as_str() == label.frame)
        })
    });
    let Some(target) = target else {
        return;
    };
    let face = world
        .resource_mut::<Assets<Font>>()
        .add(Font::from_bytes(label.font_bytes));
    let child = world
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(label.border_pct),
                right: Val::Percent(label.border_pct),
                top: Val::Percent(0.0),
                bottom: Val::Percent(0.0),
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            Pickable::IGNORE,
            Name::new(format!("{}Text", label.frame)),
        ))
        .with_child((
            Text::new(label.text),
            TextFont {
                font: bevy::text::FontSource::Handle(face),
                font_size: bevy::text::FontSize::Vh(
                    label.style.height / crate::mainmenu::FRAME_H * 100.0,
                ),
                ..default()
            },
            TextColor(crate::menu_composition::colour(label.style.disabled)),
            TextLayout::new(bevy::text::Justify::Left, bevy::text::LineBreak::NoWrap),
            TextShadow {
                offset: Vec2::ZERO,
                color: crate::menu_composition::colour(label.style.shadow_colour),
            },
            crate::glue_menu::FrameShadow(Vec2::from(label.style.shadow_offset)),
            bevy::text::FontHinting::Disabled,
            bevy::text::LineHeight::RelativeToFont(1.0),
            Pickable::IGNORE,
        ))
        .id();
    world.entity_mut(target).add_child(child);
}

/// Pending source ownership is independent of optional Options preview capability.
/// False leaves the displayed cache/tree/built choice untouched; invalidation owns
/// any later source reset. During Death the current owner retains its candidate.
fn publish_pending_control_source(
    cache: &mut MenuArtCache,
    screen: crate::menu_screens::Screen,
    source_key: &str,
) -> bool {
    if cache.screen == screen {
        return true;
    }
    let Some((target, _, _, _, candidate_key)) = cache.pending_fdf.as_ref() else {
        return true;
    };
    if *target != screen || candidate_key != source_key {
        return false;
    }
    let (screen, fdf, menu, preview, _) =
        cache.pending_fdf.take().expect("checked candidate owner");
    cache.preview = preview;
    cache.screen = screen;
    cache.fdf = Some(fdf);
    cache.main_menu = Some(menu);
    cache.fdf_failed = false;
    cache.native_loaded = false;
    true
}

/// Builds the displayed FDF control layer after source admission.
fn build_control_layer(
    mut commands: Commands,
    launcher: Res<Launcher>,
    mut cache: ResMut<MenuArtCache>,
    roots: Query<(Entity, Option<&Children>), With<ControlRoot>>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
) {
    let source_key = menu_source_key(&launcher, cache.revision);
    if !publish_pending_control_source(&mut cache, navigation.screen, &source_key) {
        return;
    }
    if navigation.built != Some(navigation.screen) {
        for (_, children) in &roots {
            for child in children.into_iter().flatten() {
                commands.entity(*child).despawn();
            }
        }
        navigation.built = Some(navigation.screen);
        // Deferred removals finish before building the new tree next frame.
        if roots.iter().any(|(_, c)| c.is_some_and(|c| !c.is_empty())) {
            return;
        }
    }
    let needs_preview = !cache
        .preview
        .matches(&menu_source_key(&launcher, cache.revision));
    let Some(fdf) = &cache.fdf else {
        return;
    };
    let empty: Vec<Entity> = roots
        .iter()
        .filter(|(_, children)| children.is_none_or(|c| c.is_empty()))
        .map(|(root, _)| root)
        .collect();
    if empty.is_empty() {
        return;
    }
    let result = if navigation.screen == crate::menu_screens::Screen::Main {
        crate::glue_menu::control_items(
            fdf,
            navigation.screen.root(),
            (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
        )
    } else {
        crate::glue_menu::control_items_for(
            fdf,
            navigation.screen.root(),
            (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
            |name| navigation.screen.includes(fdf, name),
        )
    };
    let result = result.and_then(|(mut items, unsupported)| {
        if items.iter().any(|item| item.frame == "EditionButton") {
            let install = selected_install(&launcher);
            let art =
                crate::menu_lighting::with_client_image(install.as_deref(), |source, image| {
                    pcx_play::menu_edition::ButtonArt::read(
                        image,
                        &pcx_play::scripts::AssetIdentity {
                            source: source.into(),
                            edition: "selected menu client".into(),
                            version: "reviewed Legacy 1.29.2.9231".into(),
                        },
                        launcher.expansion(),
                    )
                })
                .map_err(crate::fdf::FdfError::UnknownFrame)?;
            crate::glue_menu::edition_button_art(fdf, &mut items, &art)?;
        }
        // In Reign of Chaos the Custom Campaign entry is absent; shift the
        // following Custom Game button into its authored slot.
        let relocated_skirmish = if navigation.screen == crate::menu_screens::Screen::SinglePlayer
            && (launcher.mode.addon != Addon::Tft || !launcher.allows_addon(Addon::Tft))
        {
            relocate_skirmish_for_roc(&mut items)
        } else {
            None
        };
        Ok((items, unsupported, relocated_skirmish))
    });
    let mut prepared_preview = None;
    match result {
        Ok((items, unsupported, relocated_skirmish)) => {
            if needs_preview {
                prepared_preview = Some(prepare_options_preview(
                    &launcher,
                    cache.revision,
                    navigation.screen,
                    fdf,
                    cache.strings.as_deref(),
                    &cache.preview,
                ));
            }
            if !unsupported.is_empty() {
                warn!("Main menu frames not drawn: {unsupported:?}");
            }
            info!(
                "Main menu: {} frames from the FDF control layer",
                items.len()
            );
            for root in empty {
                crate::glue_menu::spawn(&mut commands, root, &items);
                let visible: Vec<_> = items
                    .iter()
                    .filter(|i| {
                        matches!(
                            i.kind,
                            crate::glue_menu::Kind::Button(_) | crate::glue_menu::Kind::Widget(_)
                        )
                    })
                    .map(|i| i.frame.clone())
                    .collect();
                let order = crate::menu_screens::focus_order(fdf, &visible);
                let options_ok = options_ok_enabled(navigation.screen);
                let version_label = (navigation.screen == crate::menu_screens::Screen::Main)
                    .then(|| {
                        let install = selected_install(&launcher);
                        let version =
                            crate::menu_lighting::client_version_string(install.as_deref()).ok()?;
                        let style =
                            crate::menu_text::render_style(fdf, "StandardValueTextTemplate")
                                .ok()?;
                        let skin_bytes = crate::mainmenu::art_bytes(
                            install.as_deref(),
                            crate::mainmenu::SKIN_TABLE,
                        )?;
                        let skin = std::str::from_utf8(&skin_bytes).ok()?;
                        let binding = crate::mainmenu::menu_font_file(skin, &style.font).ok()?;
                        let served = crate::mainmenu::served_font_name(&binding.file)?;
                        let font_bytes = crate::mainmenu::art_bytes_named(
                            install.as_deref(),
                            &binding.file,
                            &served,
                        )?;
                        Some((version, style, font_bytes))
                    })
                    .flatten();
                let editbox_labels =
                    load_editbox_labels(fdf, &items, selected_install(&launcher).as_deref());
                commands.queue(move |world: &mut World| {
                    configure_spawned_controls(world, root, &order, options_ok);
                    for label in editbox_labels {
                        attach_editbox_label(world, root, label);
                    }
                    if let Some(slot) = relocated_skirmish {
                        let targets: Vec<Entity> = world
                            .get::<Children>(root)
                            .map(|children| {
                                children
                                    .iter()
                                    .filter(|child| {
                                        world
                                            .get::<Name>(*child)
                                            .is_some_and(|name| name.as_str() == "SkirmishButton")
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        for target in targets {
                            crate::glue_menu::detach_source_positioning(world, target);
                            world.entity_mut(target).insert(RelocatedFrameRect(slot));
                        }
                    }
                    if let Some((version, style, font_bytes)) = version_label {
                        let face = world
                            .resource_mut::<Assets<Font>>()
                            .add(Font::from_bytes(font_bytes));
                        // Native 0x55a0f3..0x55a190 anchors bottom-right version text
                        // to MainMenuFrame BOTTOMRIGHT at (-0.013, 0.0) in 0.8 x 0.6 space.
                        let child = world
                            .spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    right: Val::Percent(0.013 / crate::mainmenu::FRAME_W * 100.0),
                                    bottom: Val::Percent(0.0),
                                    ..default()
                                },
                                Text::new(version),
                                TextFont {
                                    font: bevy::text::FontSource::Handle(face),
                                    font_size: bevy::text::FontSize::Vh(
                                        style.height / crate::mainmenu::FRAME_H * 100.0,
                                    ),
                                    ..default()
                                },
                                TextColor(crate::menu_composition::colour(style.colour)),
                                TextLayout::new(
                                    bevy::text::Justify::Right,
                                    bevy::text::LineBreak::NoWrap,
                                ),
                                TextShadow {
                                    offset: Vec2::ZERO,
                                    color: crate::menu_composition::colour(style.shadow_colour),
                                },
                                crate::glue_menu::FrameShadow(Vec2::from(style.shadow_offset)),
                                bevy::text::FontHinting::Disabled,
                                bevy::text::LineHeight::RelativeToFont(1.0),
                                Pickable::IGNORE,
                                Name::new("MainMenuVersionText"),
                            ))
                            .id();
                        world.entity_mut(root).add_child(child);
                    }
                });
            }
        }
        Err(error) => {
            warn!("Main menu control layer: {error}");
            navigation.notice =
                format!("This screen could not be loaded: {error}. Press Escape to return.");
            cache.fdf = None;
            cache.fdf_failed = true;
        }
    }
    if let Some(preview) = prepared_preview {
        cache.preview = preview;
    }
}

/// `None` leaves OK alone. `Some(false)` is the blank Options landing.
fn options_ok_enabled(screen: crate::menu_screens::Screen) -> Option<bool> {
    match screen {
        crate::menu_screens::Screen::Options(crate::menu_screens::Page::Unselected) => Some(false),
        crate::menu_screens::Screen::Options(_) => Some(true),
        _ => None,
    }
}

fn configure_spawned_controls(
    world: &mut World,
    root: Entity,
    order: &[String],
    options_ok: Option<bool>,
) {
    let targets: Vec<_> = world
        .get::<Children>(root)
        .into_iter()
        .flatten()
        .filter_map(|entity| {
            let position = world.get::<crate::menu_screens::ScreenPosition>(*entity)?;
            let index = order.iter().position(|n| n == &position.0)?;
            Some((*entity, i32::try_from(index).ok()?))
        })
        .collect();
    if let Some(enabled) = options_ok {
        for &(entity, _) in &targets {
            let ok = world
                .get::<crate::glue_menu::GlueButton>(entity)
                .is_some_and(|button| button.frame == "OKButton");
            if !ok {
                continue;
            }
            if enabled {
                world.entity_mut(entity).remove::<InteractionDisabled>();
            } else {
                world.entity_mut(entity).insert(InteractionDisabled);
            }
        }
    }
    let first = targets
        .iter()
        .filter(|(entity, _)| !world.entity(*entity).contains::<InteractionDisabled>())
        .min_by_key(|(_, index)| *index)
        .map(|(entity, _)| *entity);
    for (entity, index) in targets {
        world
            .entity_mut(entity)
            .insert(bevy::input_focus::tab_navigation::TabIndex(index));
    }
    if let Some(first) = first
        && let Some(mut focus) = world.get_resource_mut::<bevy::input_focus::InputFocus>()
    {
        focus.set(first, bevy::input_focus::FocusCause::Auto);
    }
}

fn build_setting_controls(
    mut commands: Commands,
    cache: Res<MenuArtCache>,
    launcher: Res<Launcher>,
    buttons: Query<(Entity, &crate::glue_menu::GlueButton)>,
    nodes: Query<
        (Entity, &crate::menu_screens::ScreenPosition),
        Without<crate::menu_screens::SettingControl>,
    >,
) {
    for (entity, button) in &buttons {
        if button.frame == "CustomCampaignButton" {
            if launcher.mode.addon == Addon::Tft && launcher.allows_addon(Addon::Tft) {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
        }
    }
    let Some(fdf) = cache.fdf.as_ref() else {
        return;
    };
    for (entity, position) in &nodes {
        if let Ok(Some(widget)) = crate::menu_screens::widget(fdf, &position.0) {
            crate::menu_screens::spawn_widget(&mut commands, entity, &position.0, &widget, fdf);
            crate::menu_settings::preview::attach(
                &mut commands,
                entity,
                &position.0,
                &widget,
                &cache.preview,
            );
            if let Ok(rect) = fdf.rect(
                &position.0,
                (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
            ) && let Err(error) = crate::glue_menu::decorate_setting(
                &mut commands,
                entity,
                fdf,
                &position.0,
                Vec2::new(rect.width, rect.height),
            ) {
                warn!("Setting art {}: {error}", position.0);
            }
        }
    }
}

fn measure_screen_text(
    mut cache: ResMut<MenuArtCache>,
    labels: Query<
        (&crate::glue_menu::GlueLabel, &bevy::text::TextLayoutInfo),
        Without<crate::campaign_escape_menu::EscapeLabel>,
    >,
    camera: Query<&Camera, With<bevy::ui::IsDefaultUiCamera>>,
) {
    let Some(size) = camera
        .iter()
        .next()
        .and_then(Camera::physical_viewport_size)
        .map(UVec2::as_vec2)
    else {
        return;
    };
    if size.min_element() <= 0.0 {
        return;
    }
    let Some(fdf) = cache.fdf.as_mut() else {
        return;
    };
    for (label, layout) in &labels {
        if layout.size.x > 0.0 && layout.size.y > 0.0 {
            fdf.measure_text(
                &label.frame,
                (
                    layout.size.x / size.x * crate::mainmenu::FRAME_W,
                    layout.size.y / size.y * crate::mainmenu::FRAME_H,
                ),
            );
        }
    }
}

#[derive(Resource, Default)]
struct MenuFontPolicy {
    install: Option<std::path::PathBuf>,
    attempted: bool,
    policy: Option<std::sync::Arc<pcx_play::font_pair_policy::PairPolicy>>,
}

impl MenuFontPolicy {
    fn get(
        &mut self,
        install: Option<&std::path::Path>,
    ) -> Option<std::sync::Arc<pcx_play::font_pair_policy::PairPolicy>> {
        let same = self.install.as_deref() == install;
        if !same {
            self.install = install.map(std::path::Path::to_path_buf);
            self.attempted = false;
            self.policy = None;
        }
        if !self.attempted {
            self.attempted = true;
            self.policy = crate::menu_lighting::with_client_image(install, |source, image| {
                pcx_play::font_pair_policy::PairPolicy::read(
                    image,
                    pcx_play::scripts::AssetIdentity {
                        source: source.into(),
                        edition: "selected menu client".into(),
                        version: "reviewed Legacy 1.29.2.9231".into(),
                    },
                )
            })
            .ok()
            .map(std::sync::Arc::new);
        }
        self.policy.clone()
    }
}

#[derive(Component)]
struct MenuTextMetrics {
    font: Handle<Font>,
}

type MenuTextRootQuery<'a> = (
    &'a MenuTextMetrics,
    &'a crate::hud_render::SourceFont,
    &'a ComputedUiRenderTargetInfo,
    &'a Text,
    Option<&'a TextLayout>,
    Option<&'a Children>,
    &'a mut bevy::text::TextLayoutInfo,
    &'a mut Node,
);

/// Only `NoWrap` single-line labels may shrink `Node::width` to the bitmap-tight
/// width produced by `space_source_line`. Shrinking a `WordBoundary` label below
/// Cosmic-Text's shaped advance width causes the next `text_system` pass to wrap
/// a line that already fit inside its authored FDF container width.
fn should_clamp_spaced_text_width(text_layout: Option<&TextLayout>) -> bool {
    text_layout.is_none_or(|layout| layout.linebreak == bevy::text::LineBreak::NoWrap)
}

fn space_menu_text(
    mut roots: Query<MenuTextRootQuery<'_>>,
    spans: Query<&TextSpan>,
    fonts: Res<Assets<Font>>,
) {
    for (binding, raster, target, root_text, text_layout, children, mut layout, mut node) in
        &mut roots
    {
        if !layout.is_changed() || layout.glyphs.is_empty() {
            continue;
        }
        if layout.glyphs.iter().any(|glyph| glyph.line_index != 0) {
            continue;
        }
        let Some(font) = fonts.get(&binding.font) else {
            continue;
        };
        let mut text = String::new();
        if let Some(children) = children {
            for child in children.iter() {
                if let Ok(span) = spans.get(child) {
                    text.push_str(&span.0);
                }
            }
        }
        if text.is_empty() {
            text.push_str(&root_text.0);
        }
        if text.is_empty() || text.chars().count() != layout.glyphs.len() {
            continue;
        }
        if let Ok(Some(width)) = crate::hud_render::space_source_line(
            raster,
            target,
            font,
            &text,
            layout.bypass_change_detection(),
        ) && should_clamp_spaced_text_width(text_layout)
        {
            let width = Val::Px(width / target.scale_factor());
            if node.width != width {
                node.width = width;
            }
        }
    }
}

fn menu_frame_font_is_default(
    fdf: &crate::fdf::Fdf,
    frame: &str,
    font_parent: Option<&str>,
) -> bool {
    for start in [Some(frame), font_parent].into_iter().flatten() {
        let mut current = Some(start.to_owned());
        let mut seen = std::collections::HashSet::new();
        while let Some(name) = current {
            if !seen.insert(name.clone()) {
                break;
            }
            if let Some(value) = fdf.record(&name, "FrameFont") {
                return crate::hud_render::default_font_record(&name, &value, None).is_ok();
            }
            current = fdf.frame(&name).and_then(|f| f.parent.clone());
        }
    }
    false
}

fn position_screen_nodes(
    cache: Res<MenuArtCache>,
    mut nodes: Query<(&crate::menu_screens::ScreenPosition, &mut Node)>,
    mut art: Query<(
        &crate::glue_menu::SourceArtOrigin,
        &mut crate::hud_render::SourceImageRect,
    )>,
) {
    let Some(fdf) = cache.fdf.as_ref() else {
        return;
    };
    for (position, mut node) in &mut nodes {
        if let Ok(r) = fdf.rect(
            &position.0,
            (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
        ) {
            node.left = Val::Percent(r.left / crate::mainmenu::FRAME_W * 100.0);
            node.top = Val::Percent(
                (crate::mainmenu::FRAME_H - r.top()) / crate::mainmenu::FRAME_H * 100.0,
            );
            node.width = Val::Percent(r.width / crate::mainmenu::FRAME_W * 100.0);
            node.height = Val::Percent(r.height / crate::mainmenu::FRAME_H * 100.0);
        }
    }
    for (origin, mut placed) in &mut art {
        if let Ok(r) = fdf.rect(&origin.frame, (origin.viewport[0], origin.viewport[1])) {
            let abs = crate::fdf::Rect {
                left: r.left + origin.local.left,
                bottom: r.bottom + origin.local.bottom,
                width: origin.local.width,
                height: origin.local.height,
            };
            let next = crate::glue_menu::source_image_rect(&abs, origin.viewport, origin.root);
            if placed.rect != next.rect || placed.root != next.root {
                *placed = next;
            }
        }
    }
}

/// The style a text frame declares, resolved across the menu and template texts.
fn text_style(
    main_menu: Option<&str>,
    templates: Option<&str>,
    frame: &str,
) -> Result<crate::menu_text::TextStyle, crate::menu_text::TextError> {
    let texts: Vec<&str> = [main_menu, templates].into_iter().flatten().collect();
    crate::mainmenu::menu_text_style(&texts, frame)
}

/// Overrides FDF rect lookup for labels belonging to a control relocated out of
/// its authored slot (such as RoC `SkirmishButton` moved into row 4).
#[derive(Component, Clone, Copy, Debug, PartialEq)]
struct RelocatedFrameRect(crate::fdf::Rect);

/// Removes `CustomCampaignButton` in RoC mode, keeps row 4's outer riveted
/// backdrop frame, moves `SkirmishButton` into row 4's slot, and removes the
/// orphaned outer backdrop frame centered at `SkirmishButton`'s original row.
fn relocate_skirmish_for_roc(items: &mut Vec<crate::glue_menu::Item>) -> Option<crate::fdf::Rect> {
    let pos = items
        .iter()
        .position(|item| item.frame == "CustomCampaignButton")?;
    let slot = items.remove(pos).rect;
    let skirmish_old_rect = items
        .iter_mut()
        .find(|item| item.frame == "SkirmishButton")
        .map(|skirmish| {
            let old = skirmish.rect;
            skirmish.rect = slot;
            old
        })?;
    items.retain(|item| {
        if !matches!(item.kind, crate::glue_menu::Kind::Backdrop(_)) {
            return true;
        }
        let cx = item.rect.left + item.rect.width * 0.5;
        let cy = item.rect.bottom + item.rect.height * 0.5;
        let inside_old_slot = cx >= skirmish_old_rect.left
            && cx <= skirmish_old_rect.left + skirmish_old_rect.width
            && cy >= skirmish_old_rect.bottom
            && cy <= skirmish_old_rect.bottom + skirmish_old_rect.height;
        // Outer riveted button frames span ~2.3x the inner button height,
        // while the enclosing menu panel backdrop is >10x.
        let button_sized = item.rect.width <= skirmish_old_rect.width * 2.0
            && item.rect.height <= skirmish_old_rect.height * 3.0;
        !(inside_old_slot && button_sized)
    });
    Some(slot)
}

type LabelData = (
    Entity,
    &'static crate::glue_menu::GlueLabel,
    &'static ChildOf,
    Option<&'static crate::menu_screens::SettingValue>,
    Option<&'static crate::menu_screens::LabelFontParent>,
);
type MenuLabelFilter = (
    Without<MenuTextFilled>,
    Without<crate::campaign_score_view::ScoreLabel>,
    Without<crate::campaign_escape_menu::EscapeLabel>,
);

/// Fills each label from its text frame: the authored string, its face, size,
/// colours, justification and shadow.
///
/// Every authored run is kept, in order, so `KEY_EXIT`'s interior hotkey
/// (`E|Cffffffffx|Rit`) renders "Exit" with its leading `E`. A label that cannot
/// be derived is reported and left empty, never invented.
fn apply_menu_text(
    mut commands: Commands,
    mut cache: ResMut<MenuArtCache>,
    mut fonts: ResMut<Assets<Font>>,
    labels: Query<LabelData, MenuLabelFilter>,
    buttons: Query<(
        Option<&crate::glue_menu::GlueButton>,
        Has<InteractionDisabled>,
        Option<&RelocatedFrameRect>,
    )>,
    mut nodes: Query<&mut Node>,
    mut font_policy: Option<ResMut<MenuFontPolicy>>,
) {
    let MenuArtCache {
        fonts: faces,
        skin,
        problems,
        fdf,
        strings,
        main_menu,
        templates,
        screen,
        install,
        ..
    } = &mut *cache;
    let (Some(strings), Some(fdf)) = (strings.as_deref(), fdf.as_ref()) else {
        return;
    };
    let policy = font_policy
        .as_deref_mut()
        .and_then(|cache| cache.get(install.as_deref()));
    for (entity, label, parent, dynamic, font_parent) in &labels {
        let frame = label.frame.as_str();
        let parsed = dynamic
            .map(|_| String::new())
            .or_else(|| fdf.text_value(frame))
            .ok_or_else(|| format!("{frame} has no Text"))
            .map(|key| crate::menu_text::global_string(strings, &key).unwrap_or(key))
            .and_then(|raw| crate::menu_text::Label::parse(&raw).map_err(|e| e.to_string()))
            .and_then(|parsed| {
                (if *screen == crate::menu_screens::Screen::Main {
                    text_style(main_menu.as_deref(), templates.as_deref(), frame)
                        .map_err(|e| e.to_string())
                } else {
                    crate::menu_text::render_style_with_parent(
                        fdf,
                        frame,
                        font_parent.map_or(frame, |p| p.0.as_str()),
                    )
                })
                .map(|style| (parsed, style))
                .map_err(|e| e.to_string())
            });
        let (parsed, style) = match parsed {
            Ok(found) => found,
            Err(error) => {
                warn!("Menu label {frame}: {error}");
                commands.entity(entity).insert(MenuTextFilled);
                continue;
            }
        };
        // The entry's own face, bound through the skin table. A face whose file
        // has not been read yet defers the fill; no other face is substituted.
        if !faces.contains_key(&style.font) {
            let Some(skin) = skin.as_deref() else {
                continue;
            };
            let binding = match crate::mainmenu::menu_font_file(skin, &style.font) {
                Ok(binding) => binding,
                Err(error) => {
                    if problems.insert(style.font.clone()) {
                        warn!("Menu font {:?}: {error}", style.font);
                    }
                    continue;
                }
            };
            let Some(served) = crate::mainmenu::served_font_name(&binding.file) else {
                continue;
            };
            let Some(bytes) =
                crate::mainmenu::art_bytes_named(install.as_deref(), &binding.file, &served)
            else {
                continue;
            };
            faces.insert(style.font.clone(), fonts.add(Font::from_bytes(bytes)));
        }
        info!(
            "Menu label {frame}: {:?} (hotkey {:?}), face {:?}",
            parsed.visible(),
            parsed.hotkey(),
            style.font
        );
        let font_handle = faces[&style.font].clone();
        let font = bevy::text::FontSource::Handle(font_handle.clone());
        let size = bevy::text::FontSize::Vh(style.height / crate::mainmenu::FRAME_H * 100.0);
        let (glue_button, dim, relocated) =
            buttons.get(label.button).unwrap_or((None, false, None));
        let normal = menu_colour(if dim { style.disabled } else { style.colour });
        let hot = menu_colour(if dim { style.disabled } else { style.highlight });
        let justify_offset = fdf
            .numbers(frame, "FontJustificationOffset")
            .ok()
            .flatten()
            .and_then(|offset| match offset.as_slice() {
                [x, y] if x.is_finite() && y.is_finite() => Some(Vec2::new(*x, *y)),
                _ => None,
            })
            .unwrap_or(Vec2::ZERO);
        if let Ok(mut node) = nodes.get_mut(parent.parent()) {
            // Popup title, FontJustificationV absent along INHERITS: TEXT default MIDDLE.
            node.justify_content =
                if font_parent.is_some() && fdf.record(frame, "FontJustificationV").is_none() {
                    JustifyContent::Center
                } else {
                    justify_v(style.justify_v)
                };
            node.align_items = align_h(style.justify_h);
            if justify_offset != Vec2::ZERO {
                node.padding.left = Val::Vw(justify_offset.x / crate::mainmenu::FRAME_W * 100.0);
                node.padding.top = Val::Vh(-justify_offset.y / crate::mainmenu::FRAME_H * 100.0);
            }
        }
        let mut label_entity = commands.entity(entity);
        label_entity.insert((
            TextFont {
                font: font.clone(),
                font_size: size,
                ..default()
            },
            // Keep paragraph leading out of the measured FDF anchor height.
            bevy::text::LineHeight::RelativeToFont(1.0),
            TextColor(normal),
            TextLayout::new(
                justify(style.justify_h),
                if dynamic.is_none() && fdf.record(frame, "Width").is_some() {
                    bevy::text::LineBreak::WordBoundary
                } else {
                    bevy::text::LineBreak::NoWrap
                },
            ),
            TextShadow {
                offset: Vec2::ZERO,
                color: menu_colour(style.shadow_colour),
            },
            crate::glue_menu::FrameShadow(Vec2::from(style.shadow_offset)),
        ));
        if let Some(policy) = policy.as_ref()
            && menu_frame_font_is_default(fdf, frame, font_parent.map(|p| p.0.as_str()))
        {
            label_entity.insert((
                crate::hud_render::source_font(policy, style.height / crate::mainmenu::FRAME_H),
                MenuTextMetrics { font: font_handle },
            ));
            if dynamic.is_none()
                && !parsed.visible().contains('\n')
                && fdf.record(frame, "Width").is_none()
                && let Some(button) = glue_button
                && let Some(rect) = relocated.map(|r| r.0).or_else(|| {
                    fdf.rect(
                        &button.frame,
                        (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
                    )
                    .ok()
                })
            {
                let anchor_x = match style.justify_h {
                    crate::menu_text::JustifyH::Left => rect.left,
                    crate::menu_text::JustifyH::Center => rect.left + rect.width * 0.5,
                    crate::menu_text::JustifyH::Right => rect.left + rect.width,
                } + justify_offset.x;
                let base_point = Vec2::new(anchor_x, rect.top() + justify_offset.y);
                label_entity.insert((
                    crate::glue_menu::MenuTextOrigin(base_point),
                    crate::hud_render::SourceTextBox {
                        point: base_point,
                        viewport: Vec2::new(crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
                        width: None,
                        height: rect.height,
                        font_height: style.height,
                        anchor_h: style.justify_h,
                        justify_h: style.justify_h,
                        justify_v: style.justify_v,
                    },
                ));
            }
        }
        for run in parsed.spans.iter().filter(|_| dynamic.is_none()) {
            let child = commands
                .spawn((
                    TextSpan::new(run.text.clone()),
                    // UI text picking targets spans independently of their root.
                    Pickable::IGNORE,
                    TextFont {
                        font: font.clone(),
                        font_size: size,
                        ..default()
                    },
                    bevy::text::LineHeight::RelativeToFont(1.0),
                    // Inline |CAARRGGBB...|R overrides FontDisabledColor too (e.g. KEY_OK = "|CffffffffO|RK").
                    TextColor(match run.colour {
                        Some([r, g, b, a]) => crate::menu_composition::colour_u8(r, g, b, a),
                        None if run.hotkey => hot,
                        None => normal,
                    }),
                ))
                .id();
            commands.entity(entity).add_child(child);
        }
        commands.entity(entity).insert(MenuTextFilled);
    }
}
/// The template's horizontal justification, as Bevy's text layout spells it.
fn justify(h: crate::menu_text::JustifyH) -> bevy::text::Justify {
    match h {
        crate::menu_text::JustifyH::Left => bevy::text::Justify::Left,
        crate::menu_text::JustifyH::Center => bevy::text::Justify::Center,
        crate::menu_text::JustifyH::Right => bevy::text::Justify::Right,
    }
}

/// The template's vertical justification, as the container's main axis.
fn justify_v(v: crate::menu_text::JustifyV) -> JustifyContent {
    match v {
        crate::menu_text::JustifyV::Top => JustifyContent::FlexStart,
        crate::menu_text::JustifyV::Middle => JustifyContent::Center,
        crate::menu_text::JustifyV::Bottom => JustifyContent::FlexEnd,
    }
}

/// The template's horizontal justification, as the container's cross axis.
fn align_h(h: crate::menu_text::JustifyH) -> AlignItems {
    match h {
        crate::menu_text::JustifyH::Left => AlignItems::FlexStart,
        crate::menu_text::JustifyH::Center => AlignItems::Center,
        crate::menu_text::JustifyH::Right => AlignItems::FlexEnd,
    }
}

const RENDER_SCALE_NOTE: &str = "Higher scales use more GPU power and memory to render a finer image. Menus and HUD stay at native resolution. This setting lasts for this session.";

#[derive(Component)]
struct RenderStatus;

fn render_status(
    mut initialized: Local<bool>,
    scale: Res<crate::internal_resolution::InternalResolution>,
    mut labels: Query<&mut Text, With<RenderStatus>>,
) {
    if *initialized && !scale.is_changed() {
        return;
    }
    *initialized = true;
    for mut label in &mut labels {
        let text = scale.error.as_deref().unwrap_or(RENDER_SCALE_NOTE);
        if label.0 != text {
            label.0 = text.into();
        }
    }
}

/// Log lines are capped, so a long session cannot grow the text without bound.
pub(crate) const LOG_KEEP: usize = 200;

impl Launcher {
    /// One line of the launcher's own log.
    ///
    /// Exposed so a platform layer that has no filesystem still reports through
    /// the same place the user is already reading, rather than into a second log
    /// nobody looks at.
    pub fn push_log(&mut self, line: String) {
        self.log.push(line);
        while self.log.len() > LOG_KEEP {
            self.log.remove(0);
        }
    }
}

// ------------------------------------------------------------------ systems

/// What each control reports: its selection, and how the pointer and keyboard touch it.
type PickPaintData = (
    Entity,
    Option<&'static Pick>,
    &'static mut Skin,
    &'static mut bevy::input_focus::tab_navigation::TabIndex,
    Has<InteractionDisabled>,
    Has<bevy::ui::Pressed>,
    Option<&'static Hovered>,
);

fn colour_picks(
    l: Res<Launcher>,
    page: Res<Page>,
    scale: Option<Res<crate::internal_resolution::InternalResolution>>,
    focus: Res<bevy::input_focus::InputFocus>,
    visible: Res<bevy::input_focus::InputFocusVisible>,
    mut q: Query<PickPaintData, With<LauncherControl>>,
) {
    for (entity, pick, mut skin, mut tab, disabled, pressed, hovered) in &mut q {
        let selected = match pick {
            Some(Pick::Addon(a)) => *a == l.mode.addon,
            Some(Pick::Assets(a)) => *a == l.mode.assets,
            Some(Pick::Behaviour(b)) => *b == l.mode.behaviour,
            Some(Pick::RenderScale(factor)) => *factor == scale.as_ref().map_or(1, |s| s.factor),
            Some(Pick::Page(p)) => *p == *page,
            Some(Pick::Motion | Pick::Stage | Pick::Menu) | None => false,
        };
        // The tab navigator uses a negative index to skip unavailable choices.
        let index = if disabled { -1 } else { 0 };
        if tab.0 != index {
            tab.0 = index;
        }
        let next = Skin {
            kind: skin.kind,
            hovered: !disabled && hovered.is_some_and(Hovered::get),
            selected,
            pressed: !disabled && pressed,
            focused: !disabled && visible.0 && focus.get() == Some(entity),
            disabled,
        };
        skin.set_if_neq(next);
    }
}

fn reveal_launcher_focus(
    focus: Res<bevy::input_focus::InputFocus>,
    visible: Res<bevy::input_focus::InputFocusVisible>,
    bars: Query<(&ComputedNode, &UiGlobalTransform), With<plate::TabBar>>,
    controls: Query<(&ComputedNode, &UiGlobalTransform, Option<&Pick>), With<LauncherControl>>,
    mut panels: Query<
        (&ComputedNode, &UiGlobalTransform, &mut ScrollPosition),
        With<LauncherPanel>,
    >,
) {
    if !focus.is_changed() || !visible.0 {
        return;
    }
    let Some(entity) = focus.get() else {
        return;
    };
    let Ok((control, position, pick)) = controls.get(entity) else {
        return;
    };
    // Motion is pinned alongside the tabs, but never changes the page or
    // displaces the chapter or log entry the player was reading.
    if matches!(pick, Some(Pick::Motion)) {
        return;
    }
    for (panel, origin, mut scroll) in &mut panels {
        // The tabs stay in place above the page; reveal the page's heading with them.
        if matches!(pick, Some(Pick::Page(_))) {
            scroll.0.y = 0.0;
            continue;
        }
        let panel_top = origin.affine().translation.y - panel.size().y * 0.5;
        let bottom = panel_top + panel.size().y;
        // IgnoreScroll pins the tabs over the page. Measure their actual bottom
        // edge, including any extra rows at narrow window sizes.
        let top = bars.single().map_or(panel_top, |(bar, transform)| {
            transform.affine().translation.y + bar.size().y * 0.5
        });
        let control_top = position.affine().translation.y - control.size().y * 0.5;
        let delta = if control_top < top {
            control_top - top
        } else {
            (control_top + control.size().y - bottom).max(0.0)
        };
        let max =
            ((panel.content_size().y - panel.size().y) * panel.inverse_scale_factor()).max(0.0);
        scroll.0.y = (scroll.0.y + delta * panel.inverse_scale_factor()).clamp(0.0, max);
    }
}

fn scroll_launcher(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    menu: Query<Entity, With<MenuLayer>>,
    mut panel: Query<(&mut ScrollPosition, &ComputedNode, &Hovered), With<LauncherPanel>>,
) {
    use bevy::input::mouse::MouseScrollUnit;
    for event in wheel.read() {
        if !menu.is_empty() {
            continue;
        }
        for (mut scroll, node, hovered) in &mut panel {
            if !hovered.get() {
                continue;
            }
            let dy = match event.unit {
                MouseScrollUnit::Line => event.y * 40.0,
                MouseScrollUnit::Pixel => event.y,
            };
            let max =
                ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
            scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
        }
    }
}

fn install_resolution_popup_input(app: &mut App) {
    // Opening sets focus before the new rows have their first layout.
    app.add_systems(
        PostUpdate,
        scroll_resolution_popup
            .after(bevy::ui::UiSystems::Layout)
            .before(bevy::ui::UiSystems::PostLayout),
    );
}

type PopupChoiceItem = (
    Entity,
    &'static ChildOf,
    &'static Hovered,
    &'static Children,
    &'static ResolutionChoiceColours,
);
type PopupChoiceFilter = Or<(
    With<ResolutionChoice>,
    With<DifficultyChoice>,
    With<ShadowsChoice>,
)>;

fn scroll_resolution_popup(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    mut scrolls: Query<(
        Entity,
        &mut ScrollPosition,
        &Hovered,
        &Children,
        &mut ResolutionScroll,
    )>,
    rows: Query<PopupChoiceItem, PopupChoiceFilter>,
    geometry: Query<(&ComputedNode, &UiGlobalTransform)>,
    mut text: Query<&mut TextColor>,
    focus: (
        Option<Res<bevy::input_focus::InputFocus>>,
        Option<Res<bevy::input_focus::InputFocusVisible>>,
    ),
) {
    let focused = focus.0.as_ref().and_then(|focus| focus.get());
    let visible_focus = focused.filter(|_| focus.1.as_ref().is_some_and(|visible| visible.0));
    for (entity, _, hovered, children, colours) in &rows {
        let next = if hovered.get() || visible_focus == Some(entity) {
            colours.highlight.unwrap_or(colours.normal)
        } else {
            colours.normal
        };
        for child in children {
            if let Ok(mut colour) = text.get_mut(*child)
                && colour.0 != next
            {
                colour.0 = next;
            }
        }
    }
    for event in wheel.read() {
        if !event.y.is_finite() {
            continue;
        }
        for (entity, mut scroll, hovered, children, _) in &mut scrolls {
            if !hovered.get()
                && !children
                    .iter()
                    .any(|child| rows.get(child).is_ok_and(|(_, _, hover, _, _)| hover.get()))
            {
                continue;
            }
            let Ok((node, _)) = geometry.get(entity) else {
                continue;
            };
            if !node.inverse_scale_factor().is_finite()
                || node.inverse_scale_factor() <= 0.0
                || !node.size().is_finite()
                || !node.content_size().is_finite()
            {
                continue;
            }
            let dy = match event.unit {
                bevy::input::mouse::MouseScrollUnit::Line => {
                    let Some(row) = children.iter().find_map(|child| geometry.get(child).ok())
                    else {
                        continue;
                    };
                    event.y * row.0.size().y * node.inverse_scale_factor()
                }
                bevy::input::mouse::MouseScrollUnit::Pixel => event.y * node.inverse_scale_factor(),
            };
            let max =
                ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
            if dy.is_finite() {
                scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
            }
        }
    }
    let focus_changed = focus.0.as_ref().is_some_and(|focus| focus.is_changed());
    if let Some(focused) = focused
        && let Ok((_, parent, _, _, _)) = rows.get(focused)
        && let Ok((entity, mut scroll, _, _, mut state)) = scrolls.get_mut(parent.parent())
        && let Ok((viewport, transform)) = geometry.get(entity)
        && let Ok((row, row_transform)) = geometry.get(focused)
        && viewport.inverse_scale_factor().is_finite()
        && viewport.inverse_scale_factor() > 0.0
        && viewport.size().is_finite()
        && viewport.size().min_element() > 0.0
        && viewport.content_size().is_finite()
        && row.size().is_finite()
        && (focus_changed
            || state.viewport_size != viewport.size()
            || state.inverse_scale != viewport.inverse_scale_factor())
    {
        state.viewport_size = viewport.size();
        state.inverse_scale = viewport.inverse_scale_factor();
        let viewport_top = transform.affine().translation.y - viewport.size().y * 0.5;
        let viewport_bottom = viewport_top + viewport.size().y;
        let pending = scroll.0.y / viewport.inverse_scale_factor() - viewport.scroll_position.y;
        let top = row_transform.affine().translation.y - row.size().y * 0.5 - pending;
        let bottom = top + row.size().y;
        let adjustment = if top < viewport_top {
            top - viewport_top
        } else if bottom > viewport_bottom {
            bottom - viewport_bottom
        } else {
            0.0
        };
        let max = ((viewport.content_size().y - viewport.size().y)
            * viewport.inverse_scale_factor())
        .max(0.0);
        scroll.0.y = (scroll.0.y + adjustment * viewport.inverse_scale_factor()).clamp(0.0, max);
    }
}

/// Clicks on the original main menu, dispatched by the clicked FDF frame.
///
/// Options opens the original game settings. The separate cog opens PeaceCraft
/// configuration. The edition button switches between Reign of Chaos
/// and The Frozen Throne, which rebuilds the scene, panels and logo for that
/// edition. Quit exits; a browser has no process to end, so there it returns to
/// the launcher. Every other entry is reported as not implemented rather than
/// pretending a button led somewhere.
#[derive(SystemParam)]
pub(crate) struct MenuClickQueries<'w, 's> {
    buttons: Query<
        'w,
        's,
        (
            &'static crate::glue_menu::GlueButton,
            Has<InteractionDisabled>,
        ),
        Without<crate::menu_screens::CampaignAction>,
    >,
    menu: Query<'w, 's, Entity, With<MenuLayer>>,
    cogs: Query<'w, 's, Entity, With<SettingsCog>>,
    windows: Query<'w, 's, (Entity, &'static mut Window)>,
    backend: ResMut<'w, crate::menu_settings::Backend>,
    choices: Query<'w, 's, &'static ResolutionChoice>,
    difficulty_choices: Query<'w, 's, &'static DifficultyChoice>,
    shadows_choices: Query<'w, 's, &'static ShadowsChoice>,
    popups: Query<'w, 's, Entity, With<ResolutionPopup>>,
    roots: Query<'w, 's, Entity, With<ControlRoot>>,
    cache: Res<'w, MenuArtCache>,
    route: Option<ResMut<'w, crate::campaign_in_game_options::InGameOptionsRoute>>,
    session: Option<
        Res<
            'w,
            peacecraft3::map_script_session::MapScriptSession<
                pcx_play::map_startup_host::MapStartupHost,
            >,
        >,
    >,
    #[cfg(target_arch = "wasm32")]
    diagnostic: Option<ResMut<'w, MenuActionSnapshot>>,
    _main_thread: bevy::ecs::system::NonSendMarker,
}

pub(crate) fn apply_menu_clicks(
    mut commands: Commands,
    mut launcher: ResMut<Launcher>,
    actions: Res<crate::button_actions::ButtonActions>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
    queries: MenuClickQueries,
    #[cfg(not(target_arch = "wasm32"))] mut exit: MessageWriter<AppExit>,
) {
    #[cfg(target_arch = "wasm32")]
    let mut queries = queries;
    #[cfg(target_arch = "wasm32")]
    if !actions.entities.is_empty()
        && let Some(trace) = queries.diagnostic.as_deref_mut()
    {
        trace.0 = Some(serde_json::json!({
            "frames":actions.entities.iter().take(16).map(|entity|queries.buttons.get(*entity).map_or_else(|_|format!("{entity:?}"),|(button,_)|button.frame.clone())).collect::<Vec<_>>(),
            "truncated":actions.entities.len()>16,
            "screen":format!("{:?}",navigation.screen),
            "requested":navigation.requested.map(|screen|format!("{screen:?}")),
            "transitionActive":navigation.transition_active,
            "resolutionPending":queries.backend.applying_resolution(),
            "windowCount":queries.windows.iter().count(),
        }));
    }
    if navigation.transition_active || navigation.requested.is_some() {
        return;
    }
    let MenuClickQueries {
        buttons: q,
        menu,
        cogs,
        mut windows,
        mut backend,
        choices,
        difficulty_choices,
        shadows_choices,
        popups,
        roots,
        cache,
        mut route,
        session,
        #[cfg(target_arch = "wasm32")]
            diagnostic: _,
        _main_thread: _,
    } = queries;
    let in_game_options = route.as_deref().is_some_and(|r| r.is_open());
    for entity in &actions.entities {
        if backend.applying_resolution() {
            if q.get(*entity).is_ok_and(|(button, _)| {
                matches!(button.frame.as_str(), "CancelButton" | "BackButton")
            }) {
                backend.cancel_resolution();
            }
            continue;
        }
        if navigation.transition_active || navigation.requested.is_some() {
            break;
        }
        if let Ok(choice) = choices.get(*entity) {
            if let Err(error) = crate::menu_settings::select_offer(&mut navigation, &choice.0) {
                navigation.notice = error;
            }
            for entity in &popups {
                commands.entity(entity).despawn();
            }
            focus_popup_control(&mut commands, "ResolutionMenu");
            continue;
        }
        if let Ok(choice) = difficulty_choices.get(*entity) {
            if let Err(error) =
                crate::menu_settings::set_difficulty(&mut navigation, &backend, choice.0)
            {
                navigation.notice = error;
            }
            for entity in &popups {
                commands.entity(entity).despawn();
            }
            focus_popup_control(&mut commands, crate::menu_settings::DIFFICULTY_CONTROL);
            continue;
        }
        if let Ok(choice) = shadows_choices.get(*entity) {
            if let Err(error) = crate::menu_settings::video::select(&mut navigation, choice.0) {
                navigation.notice = error;
            }
            for entity in &popups {
                commands.entity(entity).despawn();
            }
            focus_popup_control(&mut commands, crate::menu_settings::video::SHADOWS_MENU);
            continue;
        }
        if cogs.contains(*entity) {
            // A stale queued action must not bypass the original settings workflow.
            if navigation.screen == crate::menu_screens::Screen::Main {
                for e in &menu {
                    commands.entity(e).despawn();
                }
            }
            continue;
        }
        let Ok((button, disabled)) = q.get(*entity) else {
            continue;
        };
        // A click or shortcut queued before OK was disabled must not apply.
        if disabled {
            continue;
        }
        if button.frame == "CustomCampaignButton"
            && (launcher.mode.addon != Addon::Tft || !launcher.allows_addon(Addon::Tft))
        {
            navigation.notice =
                "Custom campaigns require The Frozen Throne game files and edition.".into();
            continue;
        }
        if in_game_options {
            if button.frame == crate::campaign_in_game_options::OPTIONS_CANCEL_BUTTON {
                if let (Some(route), Some(witness)) = (
                    route.as_deref_mut(),
                    session.as_deref().and_then(|s| s.session_witness()),
                ) {
                    crate::campaign_in_game_options::route_cancel_options(
                        route,
                        &mut navigation,
                        &witness,
                    );
                }
                continue;
            }
            if matches!(
                button.frame.as_str(),
                "OptionsButton"
                    | "SinglePlayerButton"
                    | "MultiPlayerButton"
                    | "LocalAreaNetworkButton"
                    | "ExitButton"
                    | "EditionButton"
            ) {
                continue;
            }
        }
        if navigation.action(&button.frame) {
            continue;
        }
        match button.frame.as_str() {
            "ResolutionMenu" => {
                for entity in &popups {
                    commands.entity(entity).despawn();
                }
                if popups.is_empty()
                    && let Ok(root) = roots.single()
                    && let Err(error) = open_resolutions(&mut commands, root, &cache, &navigation)
                {
                    navigation.notice = error;
                }
            }
            crate::menu_settings::DIFFICULTY_CONTROL => {
                for entity in &popups {
                    commands.entity(entity).despawn();
                }
                if popups.is_empty()
                    && let Ok(root) = roots.single()
                    && let Err(error) =
                        open_difficulty_popup(&mut commands, root, &cache, &navigation)
                {
                    navigation.notice = error;
                }
            }
            crate::menu_settings::video::SHADOWS_MENU => {
                for entity in &popups {
                    commands.entity(entity).despawn();
                }
                if popups.is_empty()
                    && let Ok(root) = roots.single()
                    && let Err(error) = open_shadows_popup(&mut commands, root, &cache, &navigation)
                {
                    navigation.notice = error;
                }
            }
            "OKButton" if matches!(navigation.screen, crate::menu_screens::Screen::Options(_)) => {
                if let Ok((entity, mut window)) = windows.single_mut() {
                    match crate::menu_settings::apply(
                        entity,
                        &mut navigation,
                        &mut window,
                        &mut backend,
                        &launcher,
                    ) {
                        Ok(crate::menu_settings::ApplyOutcome::Complete) => {
                            if in_game_options {
                                if let (Some(route), Some(witness)) = (
                                    route.as_deref_mut(),
                                    session.as_deref().and_then(|s| s.session_witness()),
                                ) {
                                    crate::campaign_in_game_options::route_ok_options(
                                        route,
                                        &mut navigation,
                                        &witness,
                                        Ok(()),
                                    );
                                }
                            } else {
                                navigation.open(crate::menu_screens::Screen::Main)
                            }
                        }
                        Ok(crate::menu_settings::ApplyOutcome::Pending) => {}
                        Err(error) => navigation.notice = error,
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            "ExitButton" => {
                exit.write(AppExit::Success);
            }
            #[cfg(target_arch = "wasm32")]
            "ExitButton" => {
                for e in &menu {
                    commands.entity(e).despawn();
                }
            }
            "EditionButton" => {
                let next = match launcher.mode.addon {
                    Addon::Tft => Addon::Roc,
                    Addon::Roc => Addon::Tft,
                };
                if launcher.allows_addon(next) {
                    launcher.mode.addon = next;
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            "PlayGameButton" if navigation.screen == crate::menu_screens::Screen::Skirmish => {}
            other => {
                if !crate::menu_screens::supported(other) {
                    navigation.notice = format!("{other}: this action is not available yet.");
                }
            }
        }
    }
}

fn apply_render_scale(
    actions: Res<crate::button_actions::ButtonActions>,
    picks: Query<&Pick, Without<InteractionDisabled>>,
    mut scale: ResMut<crate::internal_resolution::InternalResolution>,
) {
    for entity in &actions.entities {
        if let Ok(Pick::RenderScale(factor @ 1..=4)) = picks.get(*entity) {
            scale.factor = *factor;
        }
    }
}

/// PeaceCraft launcher actions; imported menu controls use `apply_menu_clicks`.
fn apply_clicks(
    mut l: ResMut<Launcher>,
    mut intro: ResMut<crate::intro::Intro>,
    mut commands: Commands,
    actions: Res<crate::button_actions::ButtonActions>,
    q: Query<(&Pick, Option<&InteractionDisabled>), With<Button>>,
    view: (
        ResMut<Page>,
        ResMut<ambience::Motion>,
        Option<ResMut<crate::menu_screens::Navigation>>,
    ),
    mut panels: Option<ResMut<crate::menu_sprites::MenuPanels>>,
) {
    let (mut page, mut motion, mut navigation) = view;
    if l.content_editions.is_some_and(|e| !e.allows(l.mode.addon)) {
        l.constrain_menu_edition();
    }
    if actions.entities.is_empty() {
        return;
    }
    for entity in &actions.entities {
        let Ok((p, disabled)) = q.get(*entity) else {
            continue;
        };
        // Disabled means disabled: the click is dropped here as well as being
        // greyed, so the control cannot be "fixed" by a stray pointer event.
        // `ui_widgets::Button` never presses a disabled button either.
        if disabled.is_some() {
            continue;
        }
        match p {
            Pick::Addon(a) if l.allows_addon(*a) => l.mode.addon = *a,
            Pick::Addon(_) => {}
            Pick::Assets(a) => l.mode.assets = *a,
            Pick::Behaviour(b) => l.mode.behaviour = *b,
            Pick::Page(p) => {
                page.set_if_neq(*p);
            }
            Pick::Motion => motion.0 = !motion.0,
            Pick::Stage => l.staging = true,
            Pick::RenderScale(_) => {}
            Pick::Menu => {
                if let Some(panels) = panels.as_mut() {
                    panels.reset_to_main();
                }
                if let Some(navigation) = navigation.as_mut() {
                    navigation.reset_panels();
                }
                if l.allows_addon(l.mode.addon)
                    && !intro.request_with_install(l.mode.addon == Addon::Tft, selected_install(&l))
                {
                    spawn_main_menu(&mut commands);
                }
            }
        }
    }
}

fn finish_intro(mut intro: ResMut<crate::intro::Intro>, mut commands: Commands) {
    if intro.take_finished() {
        spawn_main_menu(&mut commands);
    }
}

/// The launcher panel reads the install and its log only while it is on screen.
fn launcher_is_shown(panels: Query<&Visibility, With<LauncherPanel>>) -> bool {
    panels
        .iter()
        .any(|visibility| *visibility == Visibility::Visible)
}

/// Presents without vsync while the launcher is on screen; menus and play keep it.
fn uncap_launcher(
    panels: Query<&Visibility, With<LauncherPanel>>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    let mode = if launcher_is_shown(panels) {
        bevy::window::PresentMode::AutoNoVsync
    } else {
        bevy::window::PresentMode::default()
    };
    for mut window in &mut windows {
        if window.present_mode != mode {
            window.present_mode = mode;
        }
    }
}

fn refresh(
    mut initialized: Local<bool>,
    mut l: ResMut<Launcher>,
    readiness: Res<Readiness>,
    motion: Res<ambience::Motion>,
    scale: Option<Res<crate::internal_resolution::InternalResolution>>,
    mut readouts: Query<(&Readout, &mut Text)>,
) {
    if l.staging {
        l.staging = false;
        do_stage(&mut l);
    }
    let scale_changed = scale.as_ref().is_some_and(|s| s.is_changed());
    if *initialized
        && !l.is_changed()
        && !readiness.is_changed()
        && !motion.is_changed()
        && !scale_changed
    {
        return;
    }
    *initialized = true;
    for (readout, mut text) in &mut readouts {
        let value = match readout {
            Readout::Title => readiness.title.into(),
            Readout::Status => readiness.status.into(),
            Readout::Art => match l.mode.assets {
                AssetMode::Vanilla => "Vanilla",
                AssetMode::VanillaReforgedHd => "Classic + HD",
                AssetMode::Reforged => "Reforged",
            }
            .into(),
            Readout::Behaviour => match l.mode.behaviour {
                Behaviour::Vanilla => "Vanilla",
                Behaviour::Reforged => "Reforged",
                Behaviour::ReforgedFixes => "Fixes",
            }
            .into(),
            Readout::Scale => match scale.as_ref().map_or(1, |s| s.factor) {
                1 => "Native".into(),
                factor => format!("{factor}×"),
            },
            Readout::Motion => if motion.0 { "Motion on" } else { "Motion off" }.into(),
            Readout::Mode => l.mode.id(),
            Readout::Source => l.source.clone(),
            Readout::Detected => readiness.detected.into(),
            Readout::Log if l.log.is_empty() => "Ready.".into(),
            Readout::Log => l.log.join("\n"),
        };
        if text.0 != value {
            text.0 = value;
        }
    }
}

/// Seconds between looks for an install while the selection cannot start.
#[cfg(not(target_arch = "wasm32"))]
const LOOK_AGAIN_SECONDS: f32 = 2.0;

/// What the selected source and mode can start.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Readiness {
    ready: bool,
    title: &'static str,
    status: &'static str,
    detected: &'static str,
}

/// Looks at the install when the selection changes. Looking opens archives, so
/// after that it repeats only while something is still missing.
#[cfg(not(target_arch = "wasm32"))]
fn look_for_game(
    time: Res<Time<Real>>,
    launcher: Res<Launcher>,
    mut readiness: ResMut<Readiness>,
    mut looked: Local<Option<(String, GameMode, f32)>>,
    play: Query<(Entity, &Pick, Has<InteractionDisabled>)>,
    mut commands: Commands,
) {
    let now = time.elapsed_secs();
    let settled = looked.as_ref().is_some_and(|(source, mode, at)| {
        *source == launcher.source
            && *mode == launcher.mode
            && (readiness.ready || now - at < LOOK_AGAIN_SECONDS)
    });
    if !settled {
        readiness.set_if_neq(Readiness::of(&launcher));
        *looked = Some((launcher.source.clone(), launcher.mode, now));
    }
    for (entity, pick, disabled) in &play {
        if *pick != Pick::Menu || disabled != readiness.ready {
            continue;
        }
        if readiness.ready {
            commands.entity(entity).remove::<InteractionDisabled>();
        } else {
            commands.entity(entity).insert(InteractionDisabled);
        }
    }
}

/// The page around the browser build knows its archives and disables Play itself.
#[cfg(target_arch = "wasm32")]
fn look_for_game(launcher: Res<Launcher>, mut readiness: ResMut<Readiness>) {
    let (ready, title, status) = match launcher.content_editions {
        None => (
            true,
            "Bring your game",
            "Load its files from this page, then play.",
        ),
        Some(editions) if editions.preferred().is_none() => {
            (false, "No game yet", "Import your game archives to begin.")
        }
        Some(_) => (true, "Ready to play", "From the archives you imported."),
    };
    readiness.set_if_neq(Readiness {
        ready,
        title,
        status,
        detected: "Files from this page",
    });
}

#[cfg(not(target_arch = "wasm32"))]
impl Readiness {
    fn of(launcher: &Launcher) -> Self {
        use crate::launch::{Source, holds_edition};
        let source = classify(&launcher.source).ok();
        let detected = source
            .as_ref()
            .map_or("No local installation detected", Source::label);
        let not_ready = |title, status| Self {
            ready: false,
            title,
            status,
            detected,
        };
        let found = match &source {
            None => {
                return not_ready(
                    "No game found",
                    "Set PEACECRAFT3_INSTALL to your installed game.",
                );
            }
            Some(Source::Iso(_)) => {
                return not_ready(
                    "Not installed",
                    "A disc image was found. Play needs an installed game.",
                );
            }
            Some(Source::BattleNet(_)) => "Found in your Battle.net folder.",
            Some(Source::Directory(_)) => "Found in your game folder.",
        };
        if launcher.mode.assets == AssetMode::Reforged {
            return not_ready(
                "Not supported yet",
                "Reforged art cannot be read yet. Pick other art in Settings.",
            );
        }
        let addon = launcher.mode.addon;
        if !selected_install(launcher).is_some_and(|dir| holds_edition(&dir, addon)) {
            return not_ready(
                "Edition not found",
                match addon {
                    Addon::Roc => "This install has no readable Reign of Chaos archives.",
                    Addon::Tft => "This install has no readable Frozen Throne archives.",
                },
            );
        }
        Self {
            ready: true,
            title: "Ready to play",
            status: found,
            detected,
        }
    }
}

fn do_stage(l: &mut Launcher) {
    if l.log.is_empty() {
        l.push_log("Ready.".into());
    }
    l.push_log(format!("staging {} …", l.mode));
    let source = match classify(&l.source) {
        Ok(s) => s,
        Err(e) => {
            l.push_log(format!("✕ source rejected: {e}"));
            return;
        }
    };
    l.push_log(format!("source {} ({})", l.source, source.label()));

    let dest = format!("out/{}", l.mode.id());
    match stage(&l.mode, &source, &dest) {
        Ok(st) => {
            l.push_log(format!(
                "✓ {} archives, {} bytes",
                st.archives.len(),
                st.bytes
            ));
            for a in &st.archives {
                l.push_log(format!("    {a}"));
            }
            match st.detected_build {
                Some(v) => l.push_log(format!("✓ opened as {v}, {} files", st.file_count)),
                None => l.push_log("✕ the staged tree would not open".into()),
            }
        }
        Err(e) => l.push_log(format!("✕ {e}")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn frame_viewport_refuses_zero_size_and_preserves_nonzero_boxes() {
        // Minimized drawable: no invented 1x1 viewport.
        assert!(frame_viewport(UVec2::ZERO).is_none());
        assert!(frame_viewport(UVec2::new(0, 600)).is_none());
        assert!(frame_viewport(UVec2::new(800, 0)).is_none());
        // 4:3 containment and direct-conversion branches unchanged.
        let wide = frame_viewport(UVec2::new(1600, 900)).unwrap();
        assert_eq!(wide.physical_size, UVec2::new(1200, 900));
        assert_eq!(wide.physical_position, UVec2::new(200, 0));
        let square = frame_viewport(UVec2::new(800, 800)).unwrap();
        assert_eq!(square.physical_size, UVec2::new(800, 800));
        assert_eq!(square.physical_position, UVec2::ZERO);
        for size in [UVec2::new(1, 1), UVec2::new(800, 600), UVec2::new(600, 800)] {
            let viewport = frame_viewport(size).unwrap();
            assert!(viewport.physical_size.min_element() >= 1);
            assert!(viewport.physical_size.x <= size.x);
            assert!(viewport.physical_size.y <= size.y);
        }
    }

    #[test]
    fn launcher_controls_use_project_assets_and_have_keyboard_targets() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<Launcher>();
        world.init_resource::<Page>();
        world.init_resource::<Assets<Font>>();
        world.init_resource::<Assets<Image>>();
        world.init_resource::<Assets<ambience::LogoMaterial>>();
        world.run_system_once(setup).unwrap();
        world.run_system_once(launcher_typeface).unwrap();
        for (text_font, face) in world.query::<(&TextFont, &LauncherText)>().iter(&world) {
            let font = world.resource::<LauncherFont>().face(face.0);
            assert_eq!(text_font.font, bevy::text::FontSource::Handle(font));
        }
        let mut controls = world.query_filtered::<Entity, With<Button>>();
        // Tabs, motion, editions, Play, art and rules, scales, map and stage.
        let tabs = if cfg!(target_arch = "wasm32") { 3 } else { 4 };
        assert_eq!(controls.iter(&world).count(), tabs + 1 + 2 + 1 + 6 + 4 + 2);
        for entity in controls.iter(&world) {
            assert!(world.get::<LauncherControl>(entity).is_some());
            assert!(
                world
                    .get::<bevy::input_focus::tab_navigation::TabIndex>(entity)
                    .is_some()
            );
            assert!(world.get::<ImageNode>(entity).is_none());
        }
        for artwork in [ambience::landscape(), ambience::logo()] {
            let artwork = artwork.unwrap();
            assert!(artwork.width() > artwork.height());
        }
    }

    #[test]
    fn the_launcher_scrolls_no_further_than_its_plate() {
        use bevy::ecs::system::RunSystemOnce;
        let mut app = App::new();
        app.add_plugins(
            DefaultPlugins
                .set(bevy::render::RenderPlugin {
                    render_creation: bevy::render::settings::WgpuSettings {
                        backends: None,
                        ..default()
                    }
                    .into(),
                    ..default()
                })
                .set(window_plugin(None))
                .disable::<bevy::log::LogPlugin>()
                .disable::<bevy::audio::AudioPlugin>()
                .disable::<bevy::winit::WinitPlugin>(),
        )
        .init_resource::<Launcher>()
        .init_resource::<Assets<ambience::LogoMaterial>>()
        .insert_resource(Page::Settings)
        .add_systems(Startup, setup)
        .add_systems(Update, (launcher_typeface, plate::turn_page));
        app.finish();
        app.cleanup();
        // Shorter than the page, so there is something to scroll.
        let world = app.world_mut();
        world
            .query::<&mut Window>()
            .single_mut(world)
            .unwrap()
            .resolution
            .set(640.0, 480.0);
        for _ in 0..4 {
            app.update();
        }
        let world = app.world_mut();
        let panel = world
            .query_filtered::<Entity, With<LauncherPanel>>()
            .single(world)
            .unwrap();
        let node = world.get::<ComputedNode>(panel).unwrap();
        let (content, height) = (node.content_size().y, node.size().y);
        let children = world.get::<Children>(panel).unwrap().to_vec();
        let laid_out: f32 = children
            .iter()
            .filter(|child| {
                world.get::<Node>(**child).unwrap().position_type == PositionType::Relative
            })
            .map(|child| world.get::<ComputedNode>(*child).unwrap().size().y)
            .sum();
        assert!(laid_out > 500.0, "the settings page must be laid out");
        assert!(
            content <= laid_out + 1.0,
            "content {content} exceeds the laid-out launcher {laid_out}"
        );
        for (notches, expected) in [(-1000.0, content - height), (1000.0, 0.0)] {
            app.world_mut()
                .write_message(bevy::input::mouse::MouseWheel {
                    unit: bevy::input::mouse::MouseScrollUnit::Line,
                    x: 0.0,
                    y: notches,
                    window: Entity::PLACEHOLDER,
                    phase: bevy::input::touch::TouchPhase::Moved,
                });
            // Run directly: a frame would clear the hover, having no pointer.
            app.world_mut().entity_mut(panel).insert(Hovered(true));
            app.world_mut().run_system_once(scroll_launcher).unwrap();
            let scroll = app.world().get::<ScrollPosition>(panel).unwrap().0.y;
            assert!(
                (scroll - expected).abs() <= 1.0,
                "scrolled to {scroll}, expected {expected}"
            );
        }
    }

    /// The smallest archive that opens: a header and one empty hash slot.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn empty_archive() -> Vec<u8> {
        let mut raw = b"MPQ\x1a".to_vec();
        raw.extend(32u32.to_le_bytes()); // header size
        raw.extend(48u32.to_le_bytes()); // archive size
        raw.extend(0u16.to_le_bytes()); // format version
        raw.extend([3, 0]); // sector size shift
        raw.extend(32u32.to_le_bytes()); // hash table position
        raw.extend(48u32.to_le_bytes()); // block table position
        raw.extend(1u32.to_le_bytes()); // hash entries
        raw.extend(0u32.to_le_bytes()); // block entries
        raw.extend([0xff; 16]);
        raw
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn play_needs_the_selected_editions_archives() {
        let root = std::env::temp_dir().join(format!("pc3-readiness-{}", std::process::id()));
        let product = root.join("Warcraft III (Legacy)");
        std::fs::create_dir_all(&product).unwrap();
        let status = |expansion, assets| {
            let mut launcher = Launcher::test_source(root.display().to_string(), expansion);
            launcher.mode.assets = assets;
            Readiness::of(&launcher)
        };
        let vanilla = AssetMode::Vanilla;
        // A product folder is not a game until it holds one.
        assert!(!status(false, vanilla).ready);
        std::fs::write(product.join("War3.mpq"), b"not an archive").unwrap();
        assert!(!status(false, vanilla).ready);
        std::fs::write(product.join("War3.mpq"), empty_archive()).unwrap();
        assert!(status(false, vanilla).ready);
        assert_eq!(status(true, vanilla).title, "Edition not found");
        std::fs::write(product.join("War3x.mpq"), empty_archive()).unwrap();
        assert!(status(true, vanilla).ready);
        assert!(!status(true, AssetMode::Reforged).ready);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(status(true, vanilla).title, "No game found");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn play_is_disabled_while_there_is_nothing_to_start() {
        let mut app = App::new();
        app.insert_resource(Time::<Real>::default())
            .insert_resource(Launcher::test_source("/nonexistent".into(), true))
            .init_resource::<Readiness>()
            .add_systems(Update, look_for_game);
        let play = app.world_mut().spawn(Pick::Menu).id();
        let stage = app.world_mut().spawn(Pick::Stage).id();
        app.update();
        assert!(app.world().get::<InteractionDisabled>(play).is_some());
        assert!(app.world().get::<InteractionDisabled>(stage).is_none());
    }

    #[test]
    fn a_hidden_launcher_gives_up_keyboard_focus() {
        use bevy::ecs::system::RunSystemOnce;
        use bevy::input_focus::{FocusCause, InputFocus};
        let mut world = World::new();
        world.init_resource::<crate::intro::Intro>();
        world.init_resource::<InputFocus>();
        world.spawn((LauncherPanel, Visibility::Visible));
        let play = world.spawn(LauncherControl).id();
        let other = world.spawn_empty().id();
        let focus = |world: &mut World, entity| {
            world
                .resource_mut::<InputFocus>()
                .set(entity, FocusCause::Navigated);
            world.run_system_once(show_menu_or_launcher).unwrap();
            world.resource::<InputFocus>().get()
        };
        assert_eq!(focus(&mut world, play), Some(play));
        // Enter would press Play again behind the cinematic.
        world
            .resource_mut::<crate::intro::Intro>()
            .request_with_install(true, None);
        assert_eq!(focus(&mut world, play), None);
        assert_eq!(focus(&mut world, other), Some(other));
    }

    #[test]
    fn selection_and_focus_do_not_change_control_geometry() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<Launcher>();
        world.init_resource::<Page>();
        world.init_resource::<bevy::input_focus::InputFocus>();
        world.insert_resource(bevy::input_focus::InputFocusVisible(true));
        let entity = world
            .spawn((
                Button,
                LauncherControl,
                Pick::Addon(Addon::Roc),
                Node {
                    border: UiRect::all(Val::Px(1.0)),
                    ..default()
                },
                Skin::new(plate::Kind::Stone),
            ))
            .id();
        let node = world.get::<Node>(entity).unwrap().clone();
        world.run_system_once(colour_picks).unwrap();
        assert!(!world.get::<Skin>(entity).unwrap().selected);
        world.resource_mut::<Launcher>().mode.addon = Addon::Roc;
        world.run_system_once(colour_picks).unwrap();
        assert!(world.get::<Skin>(entity).unwrap().selected);
        world
            .resource_mut::<bevy::input_focus::InputFocus>()
            .set(entity, bevy::input_focus::FocusCause::Navigated);
        world.run_system_once(colour_picks).unwrap();
        assert!(world.get::<Skin>(entity).unwrap().focused);
        for disabled in [true, false] {
            if disabled {
                world.entity_mut(entity).insert(InteractionDisabled);
            } else {
                world.entity_mut(entity).remove::<InteractionDisabled>();
            }
            world.run_system_once(colour_picks).unwrap();
            let tab = world
                .get::<bevy::input_focus::tab_navigation::TabIndex>(entity)
                .unwrap();
            assert_eq!(tab.0 < 0, disabled);
            assert_eq!(world.get::<Skin>(entity).unwrap().focused, !disabled);
        }
        assert_eq!(*world.get::<Node>(entity).unwrap(), node);
    }

    fn launcher_focus_fixture(
        scale: f32,
        pick: Option<Pick>,
        control_y: f32,
    ) -> (App, Entity, Entity) {
        use bevy::input_focus::{InputFocus, InputFocusVisible};
        let mut app = App::new();
        app.init_resource::<InputFocus>()
            .insert_resource(InputFocusVisible(true))
            .add_systems(Update, reveal_launcher_focus);
        let panel = app
            .world_mut()
            .spawn((
                LauncherPanel,
                ComputedNode {
                    size: Vec2::new(100.0, 80.0) * scale,
                    content_size: Vec2::new(100.0, 300.0) * scale,
                    inverse_scale_factor: 1.0 / scale,
                    ..default()
                },
                UiGlobalTransform::from_translation(Vec2::new(50.0, 40.0) * scale),
                ScrollPosition(Vec2::new(0.0, 50.0)),
            ))
            .id();
        let mut control = app.world_mut().spawn((
            LauncherControl,
            ComputedNode {
                size: Vec2::new(20.0, 10.0) * scale,
                ..default()
            },
            UiGlobalTransform::from_translation(Vec2::new(40.0, control_y) * scale),
        ));
        if let Some(pick) = pick {
            control.insert(pick);
        }
        let control = control.id();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(control, bevy::input_focus::FocusCause::Navigated);
        (app, panel, control)
    }

    #[test]
    fn keyboard_return_reveals_the_entire_launcher_heading() {
        for scale in [1.0, 2.0] {
            let (mut app, panel, _) =
                launcher_focus_fixture(scale, Some(Pick::Page(Page::Play)), 15.0);
            app.update();
            assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().0.y, 0.0);
        }
    }

    #[test]
    fn keyboard_focus_clears_the_fixed_tabs_at_any_scale() {
        for scale in [1.0, 2.0] {
            for height in [20.0, 40.0] {
                let (mut app, panel, _) = launcher_focus_fixture(scale, None, 15.0);
                app.world_mut().spawn((
                    plate::TabBar,
                    ComputedNode {
                        size: Vec2::new(100.0, height) * scale,
                        ..default()
                    },
                    UiGlobalTransform::from_translation(Vec2::new(50.0, height * 0.5) * scale),
                ));
                app.update();
                let scroll = app.world().get::<ScrollPosition>(panel).unwrap();
                assert_eq!(scroll.0.y, 50.0 + 10.0 - height);
            }
        }
    }

    #[test]
    fn motion_switch_preserves_the_page_and_scroll_position() {
        let (mut app, panel, toggle) = launcher_focus_fixture(2.0, Some(Pick::Motion), 15.0);
        app.init_resource::<Launcher>()
            .init_resource::<Readiness>()
            .init_resource::<crate::intro::Intro>()
            .init_resource::<crate::button_actions::ButtonActions>()
            .insert_resource(Page::Files)
            .insert_resource(ambience::Motion(false))
            .add_systems(
                Update,
                (apply_clicks, refresh, crate::button_actions::clear).chain(),
            );
        app.world_mut().entity_mut(toggle).insert(Button);
        let label = app
            .world_mut()
            .spawn((Readout::Motion, Text::default()))
            .id();
        // Focus lands inside the fixed bar, above the scrollable area.
        app.world_mut().spawn((
            plate::TabBar,
            ComputedNode {
                size: Vec2::new(200.0, 60.0),
                ..default()
            },
            UiGlobalTransform::from_translation(Vec2::new(100.0, 30.0)),
        ));
        app.update();
        assert_eq!(app.world().get::<Text>(label).unwrap().0, "Motion off");
        for (enabled, caption) in [(true, "Motion on"), (false, "Motion off")] {
            app.world_mut()
                .resource_mut::<crate::button_actions::ButtonActions>()
                .entities
                .push(toggle);
            app.update();
            assert_eq!(app.world().resource::<ambience::Motion>().0, enabled);
            assert_eq!(app.world().get::<Text>(label).unwrap().0, caption);
            assert_eq!(*app.world().resource::<Page>(), Page::Files);
            assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().0.y, 50.0);
        }
    }

    #[test]
    fn other_launcher_controls_keep_nearest_edge_scrolling() {
        for pick in [None, Some(Pick::Menu), Some(Pick::Stage)] {
            for scale in [1.0, 2.0] {
                let (mut app, panel, _) = launcher_focus_fixture(scale, pick, 150.0);
                app.update();
                assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().0.y, 125.0);
            }
        }
    }

    #[test]
    fn launcher_reveal_preserves_pointer_and_unchanged_focus_scrolling() {
        let (mut app, panel, _) = launcher_focus_fixture(1.0, Some(Pick::Page(Page::Play)), 15.0);
        app.world_mut()
            .resource_mut::<bevy::input_focus::InputFocusVisible>()
            .0 = false;
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().0.y, 50.0);
        app.world_mut()
            .resource_mut::<bevy::input_focus::InputFocusVisible>()
            .0 = true;
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().0.y, 50.0);
    }

    /// Relative luminance per WCAG 2.1.
    fn luminance(c: Color) -> f32 {
        let s = c.to_linear();
        0.2126 * s.red + 0.7152 * s.green + 0.0722 * s.blue
    }

    fn contrast(fg: Color, bg: Color) -> f32 {
        let (a, b) = (luminance(fg), luminance(bg));
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// The palette has to be readable, not just chosen.
    ///
    /// This supplements visual checks with a stable contrast regression.
    #[test]
    fn the_palette_is_readable_against_its_own_backgrounds() {
        // The lightest stone and enamel, and the darkest gold, that
        // launcher_forge.wesl draws under a label.
        let stone = Color::srgb(0.2, 0.2, 0.2);
        let enamel = Color::srgb(0.18, 0.43, 0.25);
        let gold = Color::srgb(0.66, 0.48, 0.17);
        for (what, fg, bg) in [
            ("text on stone", TEXT, stone),
            ("dim label on stone", TEXT_DIM, stone),
            ("warning on stone", WARN, stone),
            ("selected label on enamel", TEXT, enamel),
            ("play label on gold", INK, gold),
        ] {
            let r = contrast(fg, bg);
            assert!(
                r >= 4.5,
                "{what}: contrast {r:.2} is too low to read (minimum 4.5)"
            );
        }
    }

    #[test]
    fn the_default_source_and_mode_are_the_target_build() {
        let l = Launcher::default();
        assert_eq!(l.mode.build, pcx_mpq::Version::V1_29);
        assert_eq!(l.mode.addon, Addon::Tft);
        assert_eq!(l.mode.assets, AssetMode::Vanilla);
        assert_eq!(l.mode.behaviour, Behaviour::Vanilla);
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    #[cfg(feature = "test-fixtures")]
    fn in_game_options_draw_above_the_campaign_ui_camera_and_restore_the_menu_order() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<crate::intro::Intro>();
        spawn_main_menu(&mut world.commands());
        let camera = world
            .spawn((
                Camera2d,
                bevy::ui::IsDefaultUiCamera,
                Camera {
                    order: MENU_UI_CAMERA_ORDER,
                    ..default()
                },
            ))
            .id();
        world.flush();
        let mut view =
            peacecraft3::campaign_camera::CampaignCamera::active_for_test(Entity::PLACEHOLDER);
        view.set_menu_open(true);
        world.insert_resource(view);
        world.insert_resource(crate::campaign_in_game_options::InGameOptionsRoute {
            state: crate::campaign_in_game_options::InGameRoute::Options,
            session: None,
        });
        world.run_system_once(show_menu_or_launcher).unwrap();
        let order = world.get::<Camera>(camera).unwrap().order;
        assert!(order > peacecraft3::campaign_presentation::CAMPAIGN_UI_CAMERA_ORDER);
        assert!(world.get::<Camera>(camera).unwrap().is_active);
        world
            .resource_mut::<crate::campaign_in_game_options::InGameOptionsRoute>()
            .state = crate::campaign_in_game_options::InGameRoute::Escape;
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert_eq!(
            world.get::<Camera>(camera).unwrap().order,
            MENU_UI_CAMERA_ORDER
        );
    }

    #[test]
    #[cfg(feature = "test-fixtures")]
    fn campaign_view_removes_menu_layout_and_restores_it_on_return() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.init_resource::<crate::intro::Intro>();
        spawn_main_menu(&mut world.commands());
        world.flush();
        let menu = world
            .query_filtered::<Entity, With<MenuLayer>>()
            .single(&world)
            .unwrap();
        assert_eq!(world.get::<Node>(menu).unwrap().display, Display::Grid);
        world.insert_resource(
            peacecraft3::campaign_camera::CampaignCamera::active_for_test(Entity::PLACEHOLDER),
        );
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert_eq!(world.get::<Node>(menu).unwrap().display, Display::None);
        world.clear_trackers();
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert!(!world.entity(menu).get_ref::<Node>().unwrap().is_changed());
        assert!(!world.run_system_once(campaign_is_hidden).unwrap());
        world
            .resource_mut::<peacecraft3::campaign_camera::CampaignCamera>()
            .suspend();
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert_eq!(world.get::<Node>(menu).unwrap().display, Display::Grid);
        assert!(world.run_system_once(campaign_is_hidden).unwrap());
    }

    #[test]
    #[ignore = "requires PEACECRAFT3_INSTALL with original menu FDFs"]
    fn original_panel_destination_controls_are_admitted_independently() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_INSTALL").expect("explicit original install required"),
        );
        for screen in [
            crate::menu_screens::Screen::Main,
            crate::menu_screens::Screen::SinglePlayer,
        ] {
            let (fdf, _) = read_screen_fdf(Some(&install), screen).unwrap();
            let (items, _) = crate::glue_menu::control_items_for(
                &fdf,
                screen.root(),
                (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H),
                |name| screen.includes(&fdf, name),
            )
            .unwrap();
            assert!(!items.is_empty(), "{}", screen.file());
        }
    }

    #[test]
    fn logo_visibility_follows_the_current_definition_instead_of_covering_other_screens() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(MenuArtCache {
            fdf: Some(
                crate::fdf::Fdf::parse("Frame \"SPRITE\" \"WarCraftIIILogo\" {\n}\n").unwrap(),
            ),
            ..default()
        });
        let layer = world.spawn((LogoLayer, Visibility::Hidden)).id();
        world.insert_resource(crate::menu_panel::LogoEntrance::default());
        world.run_system_once(show_logo_for_screen).unwrap();
        assert_eq!(
            *world.get::<Visibility>(layer).unwrap(),
            Visibility::Inherited
        );
        world.resource_mut::<MenuArtCache>().fdf =
            Some(crate::fdf::Fdf::parse("Frame \"FRAME\" \"OptionsMenu\" {\n}\n").unwrap());
        world.run_system_once(show_logo_for_screen).unwrap();
        assert_eq!(*world.get::<Visibility>(layer).unwrap(), Visibility::Hidden);
        world
            .resource_mut::<crate::menu_panel::LogoEntrance>()
            .elapsed_ms = 999.0;
        world.resource_mut::<MenuArtCache>().fdf =
            Some(crate::fdf::Fdf::parse("Frame \"SPRITE\" \"WarCraftIIILogo\" {\n}\n").unwrap());
        world.run_system_once(show_logo_for_screen).unwrap();
        assert_eq!(
            world
                .resource::<crate::menu_panel::LogoEntrance>()
                .elapsed_ms,
            0.0
        );
    }
    // The click tests spawn `Pressed` buttons; nothing else in the crate needs
    // the marker, so it is imported here rather than at module scope.

    use bevy::ecs::system::RunSystemOnce;
    use bevy::ui::Pressed;

    #[test]
    fn cameras_clear_settings_and_only_run_the_visible_scene() {
        use bevy::camera::ClearColorConfig;
        let mut world = World::new();
        world.init_resource::<crate::intro::Intro>();
        let ui = world
            .spawn((Camera::default(), bevy::ui::IsDefaultUiCamera))
            .id();
        let scene = world
            .spawn((
                Camera::default(),
                crate::mainmenu_scene::MainMenuSceneCamera,
            ))
            .id();
        let letterbox = world.spawn((Camera::default(), MenuLetterbox)).id();
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert!(!world.get::<Camera>(scene).unwrap().is_active);
        assert!(!world.get::<Camera>(letterbox).unwrap().is_active);
        assert!(matches!(world.get::<Camera>(ui).unwrap().clear_color,
            ClearColorConfig::Custom(color) if color == BG_APP));

        let menu = world.spawn(MenuLayer).id();
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert!(world.get::<MenuColourCamera>(ui).is_some());
        assert_eq!(
            world.get::<bevy::camera::CompositingSpace>(ui),
            Some(&bevy::camera::CompositingSpace::Srgb)
        );
        assert!(world.get::<Camera>(scene).unwrap().is_active);
        assert!(world.get::<Camera>(letterbox).unwrap().is_active);
        assert!(world.get::<Camera>(scene).unwrap().viewport.is_none());
        assert!(matches!(
            world.get::<Camera>(ui).unwrap().clear_color,
            ClearColorConfig::None
        ));

        let window = world
            .spawn(Window {
                resolution: (1600u32, 900u32).into(),
                ..default()
            })
            .id();
        world.run_system_once(show_menu_or_launcher).unwrap();
        let viewport = world.get::<Camera>(ui).unwrap().viewport.as_ref().unwrap();
        assert_eq!(viewport.physical_position, UVec2::new(200, 0));
        assert_eq!(viewport.physical_size, UVec2::new(1200, 900));
        assert_eq!(
            world
                .get::<Camera>(scene)
                .unwrap()
                .viewport
                .as_ref()
                .map(|v| (v.physical_position, v.physical_size)),
            Some((UVec2::new(200, 0), UVec2::new(1200, 900)))
        );
        world
            .get_mut::<Window>(window)
            .unwrap()
            .resolution
            .set(600.0, 900.0);
        world.run_system_once(show_menu_or_launcher).unwrap();
        let viewport = world.get::<Camera>(ui).unwrap().viewport.as_ref().unwrap();
        assert_eq!(viewport.physical_position, UVec2::new(0, 225));
        assert_eq!(viewport.physical_size, UVec2::new(600, 450));
        let scene_viewport = world.get::<Camera>(scene).unwrap().viewport.clone();
        let ui_viewport = world.get::<Camera>(ui).unwrap().viewport.clone();
        assert_eq!(
            scene_viewport
                .as_ref()
                .map(|v| (v.physical_position, v.physical_size)),
            ui_viewport
                .as_ref()
                .map(|v| (v.physical_position, v.physical_size)),
            "scene and UI share the centered picture"
        );
        assert!(world.get::<Camera>(letterbox).unwrap().is_active);

        // An unavailable original scene must not leave the settings' old pixels.
        world.despawn(scene);
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert!(world.get::<Camera>(letterbox).unwrap().is_active);
        assert!(matches!(world.get::<Camera>(ui).unwrap().clear_color,
            ClearColorConfig::Custom(color) if color == BG_APP));
        world.despawn(menu);
        world.run_system_once(show_menu_or_launcher).unwrap();
        assert!(world.get::<Camera>(ui).unwrap().viewport.is_none());
        assert!(world.get::<MenuColourCamera>(ui).is_none());
        assert!(world.get::<bevy::camera::CompositingSpace>(ui).is_none());
        assert!(!world.get::<Camera>(letterbox).unwrap().is_active);
    }

    #[test]
    fn a_consumed_activation_does_not_stage_again_until_another_activation() {
        let mut app = App::new();
        app.insert_resource(Launcher::default())
            .init_resource::<crate::intro::Intro>()
            .init_resource::<Assets<Image>>()
            .init_resource::<Page>()
            .insert_resource(ambience::Motion(true))
            .add_systems(Update, (apply_clicks, crate::button_actions::clear).chain());
        crate::button_actions::install(&mut app);
        let button = app.world_mut().spawn((Button, Pick::Stage)).id();
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity: button });
        app.update();
        assert!(app.world().resource::<Launcher>().staging);
        app.world_mut().resource_mut::<Launcher>().staging = false;
        app.update();
        assert!(!app.world().resource::<Launcher>().staging);
        app.world_mut().entity_mut(button).remove::<Pressed>();
        app.update();
        app.world_mut()
            .trigger(bevy::ui_widgets::Activate { entity: button });
        app.update();
        assert!(app.world().resource::<Launcher>().staging);
    }

    #[test]
    fn internal_resolution_is_a_separate_launcher_control() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        world.insert_resource(Launcher::default());
        world.init_resource::<crate::intro::Intro>();
        world.init_resource::<crate::internal_resolution::InternalResolution>();
        world.init_resource::<crate::button_actions::ButtonActions>();
        world.init_resource::<Page>();
        world.insert_resource(ambience::Motion(true));
        world.init_resource::<bevy::input_focus::InputFocus>();
        world.init_resource::<bevy::input_focus::InputFocusVisible>();
        let original_mode = world.resource::<Launcher>().mode.id();
        for factor in 1..=4 {
            let button = world
                .spawn((
                    Button,
                    LauncherControl,
                    Pick::RenderScale(factor),
                    Skin::new(plate::Kind::Stone),
                ))
                .id();
            world
                .resource_mut::<crate::button_actions::ButtonActions>()
                .entities = vec![button];
            world.run_system_once(apply_clicks).unwrap();
            world.run_system_once(apply_render_scale).unwrap();
            world.run_system_once(colour_picks).unwrap();
            assert_eq!(
                world
                    .resource::<crate::internal_resolution::InternalResolution>()
                    .factor,
                factor
            );
            assert!(world.get::<Skin>(button).unwrap().selected);
            assert_eq!(world.resource::<Launcher>().mode.id(), original_mode);
            assert!(!world.contains_resource::<crate::menu_screens::Navigation>());
        }
    }

    fn press(world: &mut World, frame: &str) -> Entity {
        world.init_resource::<crate::menu_screens::Navigation>();
        world.init_resource::<crate::menu_settings::Backend>();
        world.init_resource::<MenuArtCache>();
        let entry = world
            .spawn((
                Button,
                crate::glue_menu::GlueButton {
                    frame: frame.to_string(),
                    shortcut: None,
                    pushed_text_offset: Some(Vec2::ZERO),
                },
                Pressed,
            ))
            .id();
        world.insert_resource(crate::button_actions::ButtonActions {
            entities: vec![entry],
        });
        world.insert_resource(Launcher::default());
        world.init_resource::<Messages<AppExit>>();
        entry
    }

    /// Game options retain the original menu's background and do not expose staging.
    #[test]
    fn options_open_the_original_settings_screen() {
        let mut world = World::new();
        let layer = world.spawn(MenuLayer).id();
        let entry = press(&mut world, "OptionsButton");
        world.run_system_once(apply_menu_clicks).unwrap();
        assert!(
            world.get_entity(layer).is_ok(),
            "the original background is retained"
        );
        assert!(world.get_entity(entry).is_ok(), "only the layer goes");
        let navigation = world.resource::<crate::menu_screens::Navigation>();
        assert_eq!(navigation.screen, crate::menu_screens::Screen::Main);
        assert_eq!(
            navigation.requested,
            Some(crate::menu_screens::Screen::Options(
                crate::menu_screens::Page::Unselected
            ))
        );
        assert!(
            !navigation.transition_active,
            "target FDF admission must run first"
        );
    }

    fn options_draft(world: &mut World, screen: crate::menu_screens::Screen) {
        let mut navigation = world.resource_mut::<crate::menu_screens::Navigation>();
        navigation.screen = screen;
        navigation.applied.values.insert("synthetic".into(), 1.0);
        navigation.draft = navigation.applied.clone();
        navigation.draft.values.insert("synthetic".into(), 9.0);
    }

    #[test]
    fn a_disabled_ok_click_keeps_the_unselected_draft() {
        let mut world = World::new();
        world.spawn(MenuLayer);
        let entry = press(&mut world, "OKButton");
        world.entity_mut(entry).insert(InteractionDisabled);
        world.spawn(Window::default());
        options_draft(
            &mut world,
            crate::menu_screens::Screen::Options(crate::menu_screens::Page::Unselected),
        );
        world.run_system_once(apply_menu_clicks).unwrap();
        let navigation = world.resource::<crate::menu_screens::Navigation>();
        assert_eq!(
            navigation.screen,
            crate::menu_screens::Screen::Options(crate::menu_screens::Page::Unselected)
        );
        assert!(navigation.requested.is_none());
        assert!(navigation.notice.is_empty());
        assert_eq!(navigation.draft.values["synthetic"], 9.0);
    }

    #[test]
    fn an_enabled_ok_click_reaches_apply_without_committing_the_draft() {
        let mut world = World::new();
        world.spawn(MenuLayer);
        press(&mut world, "OKButton");
        world.spawn(Window::default());
        options_draft(
            &mut world,
            crate::menu_screens::Screen::Options(crate::menu_screens::Page::Gameplay),
        );
        world.run_system_once(apply_menu_clicks).unwrap();
        let navigation = world.resource::<crate::menu_screens::Navigation>();
        assert_eq!(
            navigation.screen,
            crate::menu_screens::Screen::Options(crate::menu_screens::Page::Gameplay)
        );
        assert!(navigation.requested.is_none());
        assert!(!navigation.notice.is_empty());
        assert_eq!(navigation.draft.values["synthetic"], 9.0);
        assert_eq!(navigation.applied.values["synthetic"], 1.0);
    }

    #[test]
    fn cancel_discards_the_draft_while_ok_stays_disabled() {
        let mut world = World::new();
        world.spawn(MenuLayer);
        press(&mut world, "CancelButton");
        options_draft(
            &mut world,
            crate::menu_screens::Screen::Options(crate::menu_screens::Page::Sound),
        );
        world.run_system_once(apply_menu_clicks).unwrap();
        let navigation = world.resource::<crate::menu_screens::Navigation>();
        assert_eq!(
            navigation.requested,
            Some(crate::menu_screens::Screen::Main)
        );
        assert_eq!(navigation.draft, navigation.applied);
    }

    #[test]
    fn unselected_ok_is_disabled_and_skipped_by_default_focus() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<bevy::input_focus::InputFocus>();
        let world = app.world_mut();
        let root = world.spawn_empty().id();
        let ok = world
            .spawn((
                ChildOf(root),
                Button,
                crate::menu_screens::ScreenPosition("OKButton".into()),
                crate::glue_menu::GlueButton {
                    frame: "OKButton".into(),
                    shortcut: Some('O'),
                    pushed_text_offset: None,
                },
            ))
            .id();
        let cancel = world
            .spawn((
                ChildOf(root),
                Button,
                crate::menu_screens::ScreenPosition("CancelButton".into()),
                crate::glue_menu::GlueButton {
                    frame: "CancelButton".into(),
                    shortcut: Some('C'),
                    pushed_text_offset: None,
                },
            ))
            .id();
        world.flush();
        configure_spawned_controls(
            world,
            root,
            &["OKButton".into(), "CancelButton".into()],
            Some(false),
        );
        assert!(world.entity(ok).contains::<InteractionDisabled>());
        assert!(!world.entity(cancel).contains::<InteractionDisabled>());
        assert_eq!(
            world.resource::<bevy::input_focus::InputFocus>().get(),
            Some(cancel)
        );
        crate::button_actions::install(&mut app);
        app.add_message::<bevy::input::keyboard::KeyboardInput>();
        let send = |app: &mut App| {
            app.world_mut()
                .write_message(bevy::input::keyboard::KeyboardInput {
                    key_code: KeyCode::KeyO,
                    logical_key: bevy::input::keyboard::Key::Character("o".into()),
                    state: bevy::input::ButtonState::Pressed,
                    repeat: false,
                    window: Entity::PLACEHOLDER,
                    text: None,
                });
            app.world_mut()
                .run_system_once(crate::glue_menu::shortcut_keys)
                .unwrap();
        };
        send(&mut app);
        assert!(
            app.world()
                .resource::<crate::button_actions::ButtonActions>()
                .entities
                .is_empty()
        );
        configure_spawned_controls(
            app.world_mut(),
            root,
            &["OKButton".into(), "CancelButton".into()],
            Some(true),
        );
        assert!(!app.world().entity(ok).contains::<InteractionDisabled>());
        send(&mut app);
        assert_eq!(
            app.world()
                .resource::<crate::button_actions::ButtonActions>()
                .entities,
            [ok]
        );
    }

    /// An entry without a destination leaves the menu up.
    #[test]
    fn an_unimplemented_entry_leaves_the_menu_up() {
        let mut world = World::new();
        let layer = world.spawn(MenuLayer).id();
        press(&mut world, "SinglePlayerButton");
        world.run_system_once(apply_menu_clicks).unwrap();
        assert!(world.get_entity(layer).is_ok());
    }

    #[test]
    fn campaign_controls_do_not_also_run_generic_menu_navigation() {
        let mut world = World::new();
        let entry = press(&mut world, "CampaignButtonTemplate");
        world
            .entity_mut(entry)
            .insert(crate::menu_screens::CampaignAction);
        world.run_system_once(apply_menu_clicks).unwrap();
        assert!(
            world
                .resource::<crate::menu_screens::Navigation>()
                .notice
                .is_empty()
        );
        assert_eq!(
            world
                .resource::<crate::button_actions::ButtonActions>()
                .entities,
            [entry]
        );
        world
            .entity_mut(entry)
            .remove::<crate::menu_screens::CampaignAction>();
        world.run_system_once(apply_menu_clicks).unwrap();
        assert!(
            world
                .resource::<crate::menu_screens::Navigation>()
                .notice
                .contains("not available")
        );
    }

    /// The edition button switches between the two editions.
    #[test]
    fn the_edition_button_switches_edition() {
        let mut world = World::new();
        press(&mut world, "EditionButton");
        let before = world.resource::<Launcher>().mode.addon;
        world.run_system_once(apply_menu_clicks).unwrap();
        let after = world.resource::<Launcher>().mode.addon;
        assert_ne!(before, after);
        world.run_system_once(apply_menu_clicks).unwrap();
        assert_eq!(world.resource::<Launcher>().mode.addon, before);
    }

    #[test]
    fn switching_edition_retires_the_logo_before_rebuilding_art() {
        let mut world = World::new();
        press(&mut world, "EditionButton");
        world.init_resource::<crate::menu_panel::LogoEntrance>();
        world.init_resource::<crate::glue_menu::GlueImages>();
        let install = selected_install(world.resource::<Launcher>());
        world.resource_mut::<MenuArtCache>().install = install.clone();
        world.resource_mut::<crate::glue_menu::GlueImages>().install = install;
        let layer = world.spawn(LogoLayer).id();
        for _ in 0..2 {
            let selection = {
                let launcher = world.resource::<Launcher>();
                format!("{}:{:?}", launcher.source, launcher.mode)
            };
            {
                let mut cache = world.resource_mut::<MenuArtCache>();
                cache.selection = Some(selection);
                cache.native_loaded = true;
            }
            let old = world
                .spawn((crate::menu_panel::MenuLogo, ChildOf(layer)))
                .id();
            world
                .resource_mut::<crate::menu_panel::LogoEntrance>()
                .elapsed_ms = 123.0;
            world.run_system_once(apply_menu_clicks).unwrap();
            world.run_system_once(apply_menu_art).unwrap();
            assert!(
                world.get_entity(old).is_err(),
                "previous edition logo survived"
            );
            assert!(world.get_entity(layer).is_ok());
            assert_eq!(
                world
                    .resource::<crate::menu_panel::LogoEntrance>()
                    .elapsed_ms,
                0.0
            );
            assert!(
                world
                    .resource::<crate::menu_panel::LogoEntrance>()
                    .data
                    .is_none()
            );
            let current = world
                .spawn((crate::menu_panel::MenuLogo, ChildOf(layer)))
                .id();
            world.run_system_once(apply_menu_art).unwrap();
            assert!(
                world.get_entity(current).is_ok(),
                "unchanged selection rebuilt its logo"
            );
            world.despawn(current);
        }
    }

    #[test]
    #[ignore = "requires PEACECRAFT3_INSTALL with both original edition logos"]
    fn original_edition_switch_rebuilds_the_selected_logo() {
        let install =
            std::env::var("PEACECRAFT3_INSTALL").expect("explicit original install required");
        let mut world = World::new();
        press(&mut world, "EditionButton");
        world.resource_mut::<Launcher>().source = install;
        world.init_resource::<crate::menu_panel::LogoEntrance>();
        world.init_resource::<crate::glue_menu::GlueImages>();
        world.init_resource::<Assets<Image>>();
        world.spawn(LogoLayer);
        let mut selected = Vec::new();
        for _ in 0..3 {
            world.run_system_once(apply_menu_art).unwrap();
            world.run_system_once(initialize_menu_logo).unwrap();
            let (entity, image) = world
                .query_filtered::<(Entity, &ImageNode), With<crate::menu_panel::MenuLogo>>()
                .single(&world)
                .expect("one selected logo");
            let pixels = world.resource::<Assets<Image>>().get(&image.image).unwrap();
            selected.push((entity, pixels.data.clone()));
            world.run_system_once(apply_menu_clicks).unwrap();
        }
        assert_ne!(selected[0].0, selected[1].0);
        assert_ne!(selected[1].0, selected[2].0);
        assert_ne!(selected[0].1, selected[1].1, "edition textures must differ");
        assert_eq!(
            selected[0].1, selected[2].1,
            "returning edition must restore its texture"
        );
    }

    #[test]
    fn a_base_only_demo_refuses_the_expansion_button() {
        let mut world = World::new();
        press(&mut world, "EditionButton");
        {
            let mut launcher = world.resource_mut::<Launcher>();
            launcher.content_editions = Some(crate::local_demo::MenuEditions {
                roc: true,
                tft: false,
            });
            launcher.constrain_menu_edition();
            assert_eq!(launcher.mode.addon, Addon::Roc);
        }
        world.run_system_once(apply_menu_clicks).unwrap();
        assert_eq!(world.resource::<Launcher>().mode.addon, Addon::Roc);
    }

    /// Quit exits the process.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn quit_exits() {
        let mut world = World::new();
        press(&mut world, "ExitButton");
        world.run_system_once(apply_menu_clicks).unwrap();
        let exits = world.resource::<Messages<AppExit>>();
        assert_eq!(exits.len(), 1);
    }

    fn invalidation_world(revision: u32, store: u32) -> (World, Entity, Entity) {
        let mut world = World::new();
        world.insert_resource(MenuArtCache {
            revision,
            strings: Some("x".into()),
            ..Default::default()
        });
        world.insert_resource(AssetStoreRevision(store));
        world.insert_resource(SceneLoad::default());
        world.init_resource::<crate::glue_menu::GlueImages>();
        let root = world.spawn((Node::default(), ControlRoot)).id();
        let built = world.spawn(Node::default()).id();
        world.entity_mut(root).add_child(built);
        (world, root, built)
    }

    /// A replaced asset store drops the built control layer and every parsed
    /// source, so the next frame rebuilds from the new store.
    #[test]
    fn a_new_asset_revision_rebuilds_the_control_layer() {
        let (mut world, root, built) = invalidation_world(0, 1);
        world.run_system_once(invalidate_on_asset_revision).unwrap();
        assert!(world.get_entity(built).is_err(), "the old layer survived");
        assert!(
            world.get_entity(root).is_ok(),
            "the root is kept for the rebuild"
        );
        let cache = world.resource::<MenuArtCache>();
        assert!(cache.fonts.is_empty());
        assert!(cache.fdf.is_none() && cache.strings.is_none() && cache.templates.is_none());
        assert!(cache.main_menu.is_none() && !cache.native_loaded);
    }

    /// An unchanged revision clears nothing.
    #[test]
    fn an_unchanged_revision_clears_nothing() {
        let (mut world, _, built) = invalidation_world(7, 7);
        world.run_system_once(invalidate_on_asset_revision).unwrap();
        assert!(world.get_entity(built).is_ok());
        assert!(world.resource::<MenuArtCache>().strings.is_some());
    }

    /// The control layer is built from the FDF into an empty root, once.
    #[test]
    fn the_control_layer_is_built_from_the_frame_definitions() {
        const LAYER: &str = r#"
Frame "FRAME" "MainMenuFrame" {
    SetAllPoints,
    Frame "FRAME" "ControlLayer" {
        SetAllPoints,
        Frame "GLUETEXTBUTTON" "OptionsButton" {
            Width 0.179,
            Height 0.031,
            SetPoint TOPRIGHT,"MainMenuFrame",TOPRIGHT, -0.027, -0.1,
            ControlShortcutKey "O",
        }
        Frame "GLUETEXTBUTTON" "ExitButton" {
            TabFocusDefault,
            Width 0.168,
            Height 0.031,
            SetPoint TOP,"OptionsButton",BOTTOM, 0.0, -0.1,
        }
    }
}
"#;
        let mut world = World::new();
        world.insert_resource(MenuArtCache {
            fdf: Some(crate::fdf::Fdf::parse(LAYER).expect("fixture")),
            ..Default::default()
        });
        world.insert_resource(Launcher::default());
        world.init_resource::<crate::menu_screens::Navigation>();
        world.init_resource::<Page>();
        world.init_resource::<bevy::input_focus::InputFocus>();
        world.spawn((Node::default(), ControlRoot));
        world.run_system_once(build_control_layer).unwrap();
        world.flush();
        let mut buttons = world.query::<&crate::glue_menu::GlueButton>();
        let mut frames: Vec<String> = buttons.iter(&world).map(|b| b.frame.clone()).collect();
        frames.sort();
        assert_eq!(frames, ["ExitButton", "OptionsButton"]);
        let focused = world
            .resource::<bevy::input_focus::InputFocus>()
            .get()
            .unwrap();
        assert_eq!(
            world
                .get::<crate::glue_menu::GlueButton>(focused)
                .unwrap()
                .frame,
            "ExitButton"
        );
        world.run_system_once(build_control_layer).unwrap();
        world.flush();
        assert_eq!(buttons.iter(&world).count(), 2, "built twice");
    }

    const FDF_FACES: &str = r#"
Frame "TEXT" "MenuTextTemplate" {
    FrameFont "FaceCommon", 0.013, "",
    FontJustificationH JUSTIFYCENTER,
    FontJustificationV JUSTIFYMIDDLE,
    FontFlags "FIXEDSIZE",
    FontColor 0.99 0.827 0.0705 1.0,
    FontHighlightColor 1.0 1.0 1.0 1.0,
    FontDisabledColor 0.5 0.5 0.5 1.0,
    FontShadowColor 0.0 0.0 0.0 0.9,
    FontShadowOffset 0.001 -0.001,
}
Frame "FRAME" "MainMenuFrame" {
    Frame "GLUETEXTBUTTON" "SinglePlayerButton" {
        ButtonText "SinglePlayerButtonText",
        Frame "TEXT" "SinglePlayerButtonText" INHERITS "MenuTextTemplate" {
            FrameFont "FaceA", 0.013, "",
            Text "KEY_SINGLE_PLAYER",
        }
    }
    Frame "GLUETEXTBUTTON" "BattleNetButton" {
        ButtonText "BattleNetButtonText",
        Frame "TEXT" "BattleNetButtonText" INHERITS "MenuTextTemplate" {
            Text "KEY_BATTLE_NET",
        }
    }
    Frame "GLUETEXTBUTTON" "LocalAreaNetworkButton" {
        ButtonText "LocalAreaNetworkButtonText",
        Frame "TEXT" "LocalAreaNetworkButtonText" INHERITS "MenuTextTemplate" {
            Text "KEY_LOCAL_AREA_NETWORK",
        }
    }
    Frame "GLUETEXTBUTTON" "OptionsButton" {
        ButtonText "OptionsButtonText",
        Frame "TEXT" "OptionsButtonText" INHERITS "MenuTextTemplate" {
            Text "KEY_OPTIONS",
        }
    }
    Frame "GLUETEXTBUTTON" "CreditsButton" {
        ButtonText "CreditsButtonText",
        Frame "TEXT" "CreditsButtonText" INHERITS "MenuTextTemplate" {
            Text "KEY_CREDITS",
        }
    }
    Frame "GLUETEXTBUTTON" "ExitButton" {
        ButtonText "ExitButtonText",
        Frame "TEXT" "ExitButtonText" INHERITS "MenuTextTemplate" {
            FrameFont "FaceB", 0.013, "",
            Text "KEY_EXIT",
        }
    }
}
"#;
    const STRINGS_FACES: &str = r#"
KEY_SINGLE_PLAYER        "|CffffffffS|Ringle Player",
KEY_BATTLE_NET           "|CffffffffB|Rattle.net",
KEY_LOCAL_AREA_NETWORK   "|CffffffffL|Rocal Area Network",
KEY_OPTIONS              "|CffffffffO|Rptions",
KEY_CREDITS              "|CffffffffC|Rredits",
KEY_EXIT                 "E|Cffffffffx|Rit",
"#;

    fn label(world: &mut World, frame: &str) -> Entity {
        let button = world.spawn_empty().id();
        let container = world.spawn(Node::default()).id();
        let label = world
            .spawn((
                Text::new(""),
                crate::glue_menu::GlueLabel {
                    frame: frame.to_string(),
                    button,
                },
            ))
            .id();
        world.entity_mut(container).add_child(label);
        label
    }

    #[test]
    fn generated_spans_preserve_click_when_pressed_text_moves() {
        use bevy::{
            app::{HierarchyPropagatePlugin, PropagateSet},
            camera::{ComputedCameraValues, RenderTarget, RenderTargetInfo, Viewport},
            ecs::{message::MessageCursor, system::RunSystemOnce},
            input::{ButtonState, InputPlugin, mouse::MouseButtonInput},
            picking::{DefaultPickingPlugins, events::PointerClick},
            text::{
                ComputedTextBlock, DEFAULT_FONT_DATA, FontAtlasSet, FontCx, FontHinting, LayoutCx,
                RemSize, ScaleCx, TextBounds, TextElement, TextLayoutInfo, TextPipeline,
            },
            ui::{
                ComputedUiRenderTargetInfo, ComputedUiTargetCamera, UiGlobalTransform, UiStack,
                picking_backend::UiPickingPlugin,
            },
            ui_widgets::ButtonPlugin,
            window::{CursorMoved, PrimaryWindow, WindowEvent, WindowRef},
        };
        for scale in [1.0, 2.0] {
            let mut app = App::new();
            app.add_plugins((
                MinimalPlugins,
                InputPlugin,
                DefaultPickingPlugins,
                UiPickingPlugin,
                ButtonPlugin,
                HierarchyPropagatePlugin::<ComputedUiTargetCamera>::new(PostUpdate),
                HierarchyPropagatePlugin::<ComputedUiRenderTargetInfo>::new(PostUpdate),
            ));
            app.add_message::<WindowEvent>()
                .init_resource::<UiStack>()
                .init_resource::<UiScale>()
                .init_resource::<FontCx>();
            app.add_systems(
                PostUpdate,
                bevy::ui::update::propagate_ui_target_cameras
                    .before(PropagateSet::<ComputedUiTargetCamera>::default())
                    .before(PropagateSet::<ComputedUiRenderTargetInfo>::default()),
            );
            crate::button_actions::install(&mut app);
            let mut fonts = Assets::<Font>::default();
            let font = fonts.add(Font::from_bytes(DEFAULT_FONT_DATA.to_vec()));
            app.insert_resource(fonts).insert_resource(MenuArtCache {
                fdf: Some(crate::fdf::Fdf::parse(FDF_FACES).unwrap()),
                main_menu: Some(FDF_FACES.into()),
                strings: Some(STRINGS_FACES.into()),
                fonts: [("FaceCommon".to_owned(), font)].into_iter().collect(),
                ..default()
            });
            let window = app
                .world_mut()
                .spawn((Window::default(), PrimaryWindow))
                .id();
            let camera = app
                .world_mut()
                .spawn((
                    Camera {
                        viewport: Some(Viewport {
                            physical_position: UVec2::new(37, 23),
                            physical_size: UVec2::new(400, 300),
                            ..default()
                        }),
                        computed: ComputedCameraValues {
                            target_info: Some(RenderTargetInfo {
                                physical_size: UVec2::new(600, 450),
                                scale_factor: scale,
                            }),
                            ..default()
                        },
                        ..default()
                    },
                    RenderTarget::Window(WindowRef::Entity(window)),
                ))
                .id();
            let text = label(app.world_mut(), "OptionsButtonText");
            let button = app
                .world()
                .get::<crate::glue_menu::GlueLabel>(text)
                .unwrap()
                .button;
            let container = app.world().get::<ChildOf>(text).unwrap().parent();
            app.world_mut()
                .entity_mut(button)
                .insert((
                    Node::default(),
                    Button,
                    Hovered::default(),
                    ComputedNode {
                        size: Vec2::new(120.0, 50.0),
                        inverse_scale_factor: 1.0 / scale,
                        ..default()
                    },
                    UiGlobalTransform::from_translation(Vec2::new(180.0, 90.0)),
                    InheritedVisibility::VISIBLE,
                    UiTargetCamera(camera),
                ))
                .add_child(container);
            app.world_mut()
                .entity_mut(text)
                .insert((Pickable::IGNORE, InheritedVisibility::VISIBLE));
            app.world_mut().run_system_once(apply_menu_text).unwrap();
            app.world_mut().flush();
            let spans: Vec<_> = app.world().get::<Children>(text).unwrap().iter().collect();
            assert_eq!(spans.len(), 2);
            app.world_mut()
                .run_system_once(bevy::text::load_font_assets_into_font_collection)
                .unwrap();
            let mut font_cx = app.world_mut().remove_resource::<FontCx>().unwrap();
            let (block, layout) = {
                let world = app.world();
                let mut block = ComputedTextBlock::default();
                let mut layout = TextLayoutInfo::default();
                let mut pipeline = TextPipeline::default();
                let root = (
                    text,
                    0,
                    TextElement::Text {
                        text: "",
                        font: world.get::<TextFont>(text).unwrap(),
                        color: Color::WHITE,
                        line_height: default(),
                        letter_spacing: default(),
                    },
                );
                let runs = spans.iter().map(|&entity| {
                    (
                        entity,
                        1,
                        TextElement::Text {
                            text: &world.get::<TextSpan>(entity).unwrap().0,
                            font: world.get::<TextFont>(entity).unwrap(),
                            color: world.get::<TextColor>(entity).unwrap().0,
                            line_height: default(),
                            letter_spacing: default(),
                        },
                    )
                });
                let bounds = TextBounds::UNBOUNDED;
                pipeline
                    .update_buffer(
                        world.resource::<Assets<Font>>(),
                        std::iter::once(root).chain(runs),
                        bevy::text::LineBreak::NoWrap,
                        bevy::text::Justify::Left,
                        bounds,
                        1.0,
                        &mut block,
                        &mut font_cx,
                        &mut LayoutCx::default(),
                        Vec2::new(400.0, 300.0),
                        RemSize::default(),
                    )
                    .unwrap();
                pipeline
                    .update_text_layout_info(
                        &mut layout,
                        &mut FontAtlasSet::default(),
                        &mut Assets::<Image>::default(),
                        &mut block,
                        &mut ScaleCx::default(),
                        bounds,
                        bevy::text::Justify::Left,
                        FontHinting::default(),
                    )
                    .unwrap();
                (block, layout)
            };
            assert_eq!(layout.run_geometry.len(), 2);
            let first = layout.run_geometry[0].bounds.center();
            let second = layout.run_geometry[1].bounds.center();
            let idle = Vec2::new(180.0, 90.0);
            let pointer = (Vec2::new(37.0, 23.0) + idle + second - layout.size / 2.0) / scale;
            app.world_mut().entity_mut(text).insert((
                ComputedNode {
                    size: layout.size,
                    inverse_scale_factor: 1.0 / scale,
                    ..default()
                },
                UiGlobalTransform::from_translation(idle),
                block,
                layout,
            ));
            {
                let mut stack = app.world_mut().resource_mut::<UiStack>();
                stack.uinodes = vec![button, text];
                stack.partition = std::iter::once(0..2).collect();
            }
            app.update();
            app.update();
            app.world_mut()
                .write_message(WindowEvent::CursorMoved(CursorMoved {
                    window,
                    position: pointer,
                    delta: None,
                }));
            app.update();
            assert!(app.world().get::<Hovered>(button).unwrap().get());
            let mut clicks = MessageCursor::<PointerClick>::default();
            app.world_mut()
                .write_message(WindowEvent::MouseButtonInput(MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Pressed,
                }));
            app.update();
            assert!(app.world().entity(button).contains::<bevy::ui::Pressed>());
            // Move only the label by a synthetic distance derived from its shaped runs.
            *app.world_mut().get_mut::<UiGlobalTransform>(text).unwrap() =
                UiGlobalTransform::from_translation(idle + second - first);
            app.update();
            assert!(app.world().get::<Hovered>(button).unwrap().get());
            app.world_mut()
                .write_message(WindowEvent::MouseButtonInput(MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Released,
                }));
            app.update();
            let click_targets: Vec<_> = clicks
                .read(app.world().resource::<Messages<PointerClick>>())
                .map(|event| event.entity)
                .collect();
            assert_eq!(
                app.world()
                    .resource::<crate::button_actions::ButtonActions>()
                    .entities,
                [button],
                "scale={scale}, click={click_targets:?}"
            );
            assert_eq!(click_targets, [button]);
            assert!(!app.world().entity(button).contains::<bevy::ui::Pressed>());
            app.world_mut()
                .run_system_once(crate::button_actions::clear)
                .unwrap();
            app.update();
            assert!(
                app.world()
                    .resource::<crate::button_actions::ButtonActions>()
                    .entities
                    .is_empty()
            );
        }
    }

    /// Each label takes **its own** text frame's face, on the root and on every
    /// run, and unrelated text is left alone.
    #[test]
    fn each_label_takes_its_own_face_and_leaves_other_text_alone() {
        let mut faces = Assets::<Font>::default();
        let face_a = faces.add(Font::from_bytes(Vec::new()));
        let face_b = faces.add(Font::from_bytes(Vec::new()));
        let mut world = World::new();
        world.insert_resource(faces);
        let mut fonts = std::collections::HashMap::new();
        fonts.insert("FaceA".to_string(), face_a.clone());
        fonts.insert("FaceB".to_string(), face_b.clone());
        world.insert_resource(MenuArtCache {
            fdf: Some(crate::fdf::Fdf::parse(FDF_FACES).expect("fixture")),
            main_menu: Some(FDF_FACES.to_string()),
            strings: Some(STRINGS_FACES.to_string()),
            fonts,
            ..Default::default()
        });
        let single = label(&mut world, "SinglePlayerButtonText");
        let exit = label(&mut world, "ExitButtonText");
        let unrelated = world
            .spawn(TextFont {
                font: bevy::text::FontSource::default(),
                font_size: bevy::text::FontSize::Px(12.0),
                ..default()
            })
            .id();

        world.run_system_once(apply_menu_text).expect("runs");

        for (root, want, visible) in [(single, &face_a, "Single Player"), (exit, &face_b, "Exit")] {
            assert_eq!(
                world.get::<TextFont>(root).unwrap().font,
                bevy::text::FontSource::Handle(want.clone())
            );
            let children: Vec<Entity> = world.get::<Children>(root).unwrap().iter().collect();
            let joined: String = children
                .iter()
                .map(|c| world.get::<TextSpan>(*c).unwrap().0.clone())
                .collect();
            assert_eq!(joined, visible, "the runs do not spell the label");
            for child in children {
                assert_eq!(
                    world.get::<TextFont>(child).unwrap().font,
                    bevy::text::FontSource::Handle(want.clone())
                );
            }
            // The authored shadow is carried in frame units for placement.
            assert_eq!(
                world.get::<crate::glue_menu::FrameShadow>(root).unwrap().0,
                Vec2::new(0.001, -0.001)
            );
        }
        assert_eq!(
            world.get::<TextFont>(unrelated).unwrap().font,
            bevy::text::FontSource::default(),
            "unrelated text was overwritten"
        );
    }

    /// A label whose face has no loaded handle and no readable file defers its
    /// fill rather than borrowing another face.
    #[test]
    fn a_missing_face_defers_the_label() {
        let mut world = World::new();
        world.init_resource::<Assets<Font>>();
        world.insert_resource(MenuArtCache {
            fdf: Some(crate::fdf::Fdf::parse(FDF_FACES).expect("fixture")),
            main_menu: Some(FDF_FACES.to_string()),
            strings: Some(STRINGS_FACES.to_string()),
            ..Default::default()
        });
        let exit = label(&mut world, "ExitButtonText");
        world.run_system_once(apply_menu_text).expect("runs");
        assert!(world.get::<MenuTextFilled>(exit).is_none());
        assert!(world.get::<Children>(exit).is_none_or(|c| c.is_empty()));
    }

    #[test]
    fn popup_title_omitted_vertical_is_middle_and_authored_vertical_wins() {
        let fdf = crate::fdf::Fdf::parse(
            r#"
Frame "TEXT" "Bare" {
    FrameFont "FaceA", 0.025, "",
    Text "KEY_EXIT",
}
Frame "TEXT" "TopParent" INHERITS "Bare" {
    FontJustificationV JUSTIFYTOP,
}
Frame "TEXT" "Pinned" INHERITS "TopParent" {
}
Frame "TEXT" "Broken" INHERITS "Bare" {
    FontJustificationV SIDEWAYS,
}
"#,
        )
        .unwrap();
        let mut faces = Assets::<Font>::default();
        let face = faces.add(Font::from_bytes(Vec::new()));
        let mut world = World::new();
        let cases = [
            ("Bare", true, JustifyContent::Center),
            ("Pinned", true, JustifyContent::FlexStart),
            ("Bare", false, JustifyContent::FlexStart),
            ("Broken", true, JustifyContent::Default),
        ]
        .map(|(frame, popup, expected)| {
            let entity = label(&mut world, frame);
            if popup {
                world
                    .entity_mut(entity)
                    .insert(crate::menu_screens::LabelFontParent("Title".into()));
            }
            (frame, entity, expected)
        });
        world.insert_resource(faces);
        world.insert_resource(MenuArtCache {
            fdf: Some(fdf),
            strings: Some(STRINGS_FACES.to_string()),
            fonts: std::collections::HashMap::from([("FaceA".into(), face.clone())]),
            screen: crate::menu_screens::Screen::Options(crate::menu_screens::Page::Video),
            ..Default::default()
        });
        world.run_system_once(apply_menu_text).unwrap();
        for (frame, entity, expected) in cases {
            let parent = world.get::<ChildOf>(entity).unwrap().parent();
            assert_eq!(
                world.get::<Node>(parent).unwrap().justify_content,
                expected,
                "{frame}"
            );
            let font = &world.get::<TextFont>(entity).unwrap().font;
            if frame == "Broken" {
                assert_eq!(*font, TextFont::default().font);
                assert!(
                    world
                        .get::<Children>(entity)
                        .is_none_or(|children| children.is_empty())
                );
            } else {
                assert_eq!(*font, bevy::text::FontSource::Handle(face.clone()));
            }
            assert!(world.get::<MenuTextFilled>(entity).is_some());
        }
    }
}

#[cfg(test)]
mod menu_focus_tests {
    use super::*;
    use bevy::{
        camera::NormalizedRenderTarget,
        ecs::system::SystemState,
        input::{InputPlugin, keyboard::KeyboardInput},
        input_focus::{
            FocusCause, InputDispatchPlugin, InputFocus, InputFocusPlugin,
            pointer_focus::PointerFocusPlugin,
            tab_navigation::{
                NavAction, TabGroup, TabIndex, TabNavigation, TabNavigationError,
                TabNavigationPlugin,
            },
        },
        picking::{
            backend::HitData,
            events::{Pointer, PointerClick, PointerPress},
            pointer::{Location, PointerButton, PointerId},
        },
        ui_widgets::{Button, ButtonPlugin},
        window::PrimaryWindow,
    };
    struct Fixture {
        app: App,
        window: Entity,
        root: Entity,
        blank: Entity,
        owner: Entity,
        other: Entity,
    }
    fn fixture(fixed: bool, early: bool) -> Fixture {
        let mut app = App::new();
        if fixed && early {
            app.add_observer(menu_acquire_focus);
        }
        app.add_plugins((
            InputPlugin,
            InputFocusPlugin,
            InputDispatchPlugin,
            PointerFocusPlugin,
            TabNavigationPlugin,
            ButtonPlugin,
        ));
        crate::button_actions::install(&mut app);
        if fixed && !early {
            app.add_observer(menu_acquire_focus);
        }
        let window = app
            .world_mut()
            .spawn((Window::default(), PrimaryWindow))
            .id();
        let root = app
            .world_mut()
            .spawn((
                MenuLayer,
                TabGroup {
                    modal: true,
                    order: 0,
                },
            ))
            .id();
        let blank = app.world_mut().spawn(ChildOf(root)).id();
        let owner = app
            .world_mut()
            .spawn((
                Button,
                TabIndex(0),
                ChildOf(root),
                crate::glue_menu::GlueButton {
                    frame: "ResolutionMenu".into(),
                    shortcut: None,
                    pushed_text_offset: None,
                },
            ))
            .id();
        let other = app
            .world_mut()
            .spawn((Button, TabIndex(1), ChildOf(root)))
            .id();
        app.update();
        app.world_mut()
            .resource_mut::<InputFocus>()
            .set(other, FocusCause::Navigated);
        Fixture {
            app,
            window,
            root,
            blank,
            owner,
            other,
        }
    }
    fn pointer() -> Pointer {
        Pointer::new(
            PointerId::Mouse,
            Location {
                target: NormalizedRenderTarget::None {
                    width: 1,
                    height: 1,
                },
                position: Vec2::ZERO,
            },
        )
    }
    fn press(f: &mut Fixture, entity: Entity) {
        f.app.world_mut().trigger(PointerPress {
            entity,
            pointer: pointer(),
            button: PointerButton::Primary,
            hit: HitData::new(entity, 0.0, None, None),
            count: 1,
        });
        f.app.world_mut().flush();
    }
    fn next(f: &mut Fixture) -> Result<Entity, TabNavigationError> {
        let mut system = SystemState::<(Res<InputFocus>, TabNavigation)>::new(f.app.world_mut());
        let (focus, nav) = system.get(f.app.world()).unwrap();
        nav.navigate(&focus, NavAction::Next)
    }
    fn popup(f: &mut Fixture) -> (Entity, Entity, Entity) {
        let popup = f
            .app
            .world_mut()
            .spawn((
                ResolutionPopup,
                TabGroup {
                    modal: true,
                    order: 1,
                },
                ChildOf(f.root),
            ))
            .id();
        let blank = f.app.world_mut().spawn(ChildOf(popup)).id();
        let choice = f
            .app
            .world_mut()
            .spawn((Button, TabIndex(0), ChildOf(popup)))
            .id();
        f.app
            .world_mut()
            .resource_mut::<InputFocus>()
            .set(choice, FocusCause::Auto);
        (popup, blank, choice)
    }
    #[test]
    fn baseline_blank_press_loses_focus_and_tab_cannot_enter_modal_menu() {
        let mut f = fixture(false, false);
        let blank = f.blank;
        press(&mut f, blank);
        assert_eq!(f.app.world().resource::<InputFocus>().get(), None);
        assert!(matches!(
            next(&mut f),
            Err(TabNavigationError::NoFocusableEntities)
        ));
    }
    #[test]
    fn blank_menu_press_retains_enabled_focus_and_tab_navigation() {
        for early in [false, true] {
            let mut f = fixture(true, early);
            let blank = f.blank;
            press(&mut f, blank);
            assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(f.other));
            assert_eq!(next(&mut f), Ok(f.owner));
        }
    }
    #[test]
    fn blank_campaign_menu_press_retains_enabled_focus_and_tab_navigation() {
        for early in [false, true] {
            let mut f = fixture(true, early);
            f.app
                .world_mut()
                .entity_mut(f.root)
                .remove::<MenuLayer>()
                .insert(crate::campaign_escape_menu::EscapeRoot);
            let blank = f.blank;
            press(&mut f, blank);
            assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(f.other));
            assert_eq!(next(&mut f), Ok(f.owner));
        }
    }
    #[test]
    fn outside_popup_blank_press_dismisses_and_restores_owner() {
        for early in [false, true] {
            let mut f = fixture(true, early);
            let (popup, _, _) = popup(&mut f);
            let blank = f.blank;
            press(&mut f, blank);
            assert!(f.app.world().get_entity(popup).is_err());
            assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(f.owner));
            assert_eq!(next(&mut f), Ok(f.other));
        }
    }
    #[test]
    fn outside_popup_button_press_restores_owner_but_completed_action_still_runs() {
        for early in [false, true] {
            let mut f = fixture(true, early);
            let (popup, _, _) = popup(&mut f);
            let other = f.other;
            press(&mut f, other);
            assert!(f.app.world().get_entity(popup).is_err());
            assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(f.owner));
            f.app.world_mut().trigger(PointerClick {
                entity: other,
                pointer: pointer(),
                button: PointerButton::Primary,
                hit: HitData::new(other, 0.0, None, None),
                duration: std::time::Duration::from_millis(1),
                count: 1,
            });
            f.app.world_mut().flush();
            assert_eq!(
                f.app
                    .world()
                    .resource::<crate::button_actions::ButtonActions>()
                    .entities,
                [other]
            );
        }
    }
    #[test]
    fn popup_blank_press_retains_choice_and_inside_choice_does_not_dismiss() {
        let mut f = fixture(true, false);
        let (popup, blank, choice) = popup(&mut f);
        press(&mut f, blank);
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(choice));
        press(&mut f, choice);
        assert!(f.app.world().get_entity(popup).is_ok());
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(choice));
        assert_eq!(next(&mut f), Ok(choice));
    }
    #[test]
    fn nonmenu_window_blank_click_still_clears_focus() {
        let mut f = fixture(true, false);
        let outside = f.app.world_mut().spawn(ChildOf(f.window)).id();
        press(&mut f, outside);
        assert_eq!(f.app.world().resource::<InputFocus>().get(), None);
    }
    #[test]
    fn disabled_previous_control_is_not_retained() {
        let mut f = fixture(true, false);
        let blank = f.blank;
        f.app
            .world_mut()
            .entity_mut(f.other)
            .insert(InteractionDisabled);
        press(&mut f, blank);
        assert_eq!(f.app.world().resource::<InputFocus>().get(), None);
    }
    #[test]
    fn explicit_acquire_focus_uses_the_same_scoped_boundary() {
        let mut f = fixture(true, false);
        f.app.world_mut().trigger(bevy::input_focus::AcquireFocus {
            focused_entity: f.blank,
            window: f.window,
        });
        f.app.world_mut().flush();
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(f.other));
        assert_eq!(next(&mut f), Ok(f.owner));
        // InputDispatchPlugin is included; its actual keyboard message type is linked.
        assert!(f.app.world().contains_resource::<Messages<KeyboardInput>>());
    }

    #[test]
    fn arrow_keys_navigate_modal_popup_and_enter_activates_focused_button() {
        use bevy::ecs::system::RunSystemOnce;
        let mut f = fixture(true, false);
        f.app.init_resource::<crate::menu_screens::Navigation>();
        f.app.init_resource::<crate::menu_settings::Backend>();
        f.app
            .init_resource::<bevy::input_focus::InputFocusVisible>();
        let (popup, _, choice0) = popup(&mut f);
        let choice1 = f
            .app
            .world_mut()
            .spawn((Button, TabIndex(1), ChildOf(popup)))
            .id();
        f.app.world_mut().flush();
        f.app
            .world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowDown);
        f.app
            .world_mut()
            .run_system_once(menu_arrow_and_enter_keys)
            .unwrap();
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(choice1));
        assert!(
            f.app
                .world()
                .resource::<bevy::input_focus::InputFocusVisible>()
                .0
        );
        // Modifiers suppress arrow navigation.
        {
            let mut keys = f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::ControlLeft);
            keys.press(KeyCode::ArrowUp);
        }
        f.app
            .world_mut()
            .run_system_once(menu_arrow_and_enter_keys)
            .unwrap();
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(choice1));
        {
            let mut keys = f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::ArrowUp);
        }
        f.app
            .world_mut()
            .run_system_once(menu_arrow_and_enter_keys)
            .unwrap();
        assert_eq!(f.app.world().resource::<InputFocus>().get(), Some(choice0));
        let activated = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = std::sync::Arc::clone(&activated);
        f.app
            .add_observer(move |event: On<bevy::ui_widgets::Activate>| {
                seen.lock().unwrap().push(event.entity);
            });
        {
            let mut keys = f.app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.reset_all();
            keys.press(KeyCode::NumpadEnter);
        }
        f.app
            .world_mut()
            .run_system_once(menu_arrow_and_enter_keys)
            .unwrap();
        f.app.world_mut().flush();
        assert_eq!(*activated.lock().unwrap(), [choice0]);
    }
}

#[cfg(test)]
mod resize_bridge_tests {
    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use bevy::ecs::system::RunSystemOnce;
    use bevy::{
        camera::{CameraUpdateSystems, Projection, RenderTarget, Viewport},
        render::{camera::camera_system, texture::ManualTextureViews},
        window::{PrimaryWindow, WindowCreated, WindowResized, WindowScaleFactorChanged},
    };
    struct Fixture {
        app: App,
        window: Entity,
        full: Entity,
        bounded: Entity,
        panels: Entity,
    }
    fn fixture(bridge: bool) -> Fixture {
        let mut app = App::new();
        app.add_message::<WindowCreated>()
            .add_message::<WindowResized>()
            .add_message::<WindowScaleFactorChanged>()
            .add_message::<AssetEvent<Image>>()
            .init_resource::<Assets<Image>>()
            .init_resource::<ManualTextureViews>()
            .add_systems(PostUpdate, camera_system.in_set(CameraUpdateSystems));
        if bridge {
            app.add_systems(
                PostUpdate,
                synchronize_window_camera_size.before(CameraUpdateSystems),
            );
        }
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: (1280u32, 720u32).into(),
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        let full = app
            .world_mut()
            .spawn((
                Camera::default(),
                RenderTarget::default(),
                Projection::default(),
            ))
            .id();
        let make_bounded = || {
            (
                Camera {
                    viewport: Some(Viewport {
                        physical_position: UVec2::new(160, 0),
                        physical_size: UVec2::new(960, 720),
                        ..default()
                    }),
                    ..default()
                },
                RenderTarget::default(),
                Projection::default(),
            )
        };
        let bounded = app.world_mut().spawn(make_bounded()).id();
        let panels = app.world_mut().spawn(make_bounded()).id();
        app.update();
        Fixture {
            app,
            window,
            full,
            bounded,
            panels,
        }
    }
    fn set_size(f: &mut Fixture, width: u32, height: u32) {
        f.app
            .world_mut()
            .get_mut::<Window>(f.window)
            .unwrap()
            .resolution
            .set_physical_resolution(width, height);
        let bounded_width = height * 4 / 3;
        for entity in [f.bounded, f.panels] {
            f.app
                .world_mut()
                .get_mut::<Camera>(entity)
                .unwrap()
                .viewport = Some(Viewport {
                physical_position: UVec2::new(width.saturating_sub(bounded_width) / 2, 0),
                physical_size: UVec2::new(width.min(bounded_width), height),
                ..default()
            });
        }
    }
    fn sizes(f: &Fixture) -> [Option<UVec2>; 3] {
        [f.full, f.bounded, f.panels].map(|entity| {
            f.app
                .world()
                .get::<Camera>(entity)
                .unwrap()
                .physical_target_size()
        })
    }
    #[test]
    fn baseline_programmatic_shrink_splits_camera_target_sizes_until_acknowledgement() {
        let mut f = fixture(false);
        assert_eq!(sizes(&f), [Some(UVec2::new(1280, 720)); 3]);
        set_size(&mut f, 752, 420);
        f.app.update();
        assert_eq!(
            sizes(&f),
            [
                Some(UVec2::new(1280, 720)),
                Some(UVec2::new(752, 420)),
                Some(UVec2::new(752, 420))
            ]
        );
        f.app.world_mut().write_message(WindowResized {
            window: f.window,
            width: 752.0,
            height: 420.0,
        });
        f.app.update();
        assert_eq!(sizes(&f), [Some(UVec2::new(752, 420)); 3]);
    }
    #[test]
    fn bridge_refreshes_full_and_bounded_cameras_in_same_frame_for_shrink_and_grow() {
        let mut f = fixture(true);
        for (width, height) in [(752, 420), (1280, 720), (752, 420)] {
            set_size(&mut f, width, height);
            f.app.update();
            assert_eq!(sizes(&f), [Some(UVec2::new(width, height)); 3]);
            assert!(
                f.app
                    .world()
                    .get::<Camera>(f.full)
                    .unwrap()
                    .viewport
                    .is_none()
            );
        }
    }
    #[test]
    fn duplicate_native_acknowledgement_does_not_change_bridge_result() {
        let mut f = fixture(true);
        set_size(&mut f, 752, 420);
        f.app.update();
        f.app.world_mut().write_message(WindowResized {
            window: f.window,
            width: 752.0,
            height: 420.0,
        });
        f.app.update();
        assert_eq!(sizes(&f), [Some(UVec2::new(752, 420)); 3]);
    }
    #[test]
    fn bridge_clears_observation_without_primary_window_and_tracks_replacement() {
        let mut f = fixture(true);
        f.app
            .world_mut()
            .entity_mut(f.window)
            .remove::<PrimaryWindow>();
        f.app.update();
        let replacement = f
            .app
            .world_mut()
            .spawn((
                Window {
                    resolution: (752u32, 420u32).into(),
                    ..default()
                },
                PrimaryWindow,
            ))
            .id();
        f.app.update();
        assert_ne!(replacement, f.window);
        assert_eq!(sizes(&f), [Some(UVec2::new(752, 420)); 3]);
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn stage_pending_source(
        cache: &mut MenuArtCache,
        screen: crate::menu_screens::Screen,
        label: &str,
        key: String,
    ) -> (
        *const crate::fdf::Frame,
        std::sync::Arc<crate::menu_settings::preview::Snapshot>,
    ) {
        let fdf = crate::fdf::Fdf::parse(&format!("Frame \"FRAME\" \"{label}\" {{\n}}\n")).unwrap();
        let pointer = fdf.frames().as_ptr();
        let preview = std::sync::Arc::clone(&cache.preview);
        cache.pending_fdf = Some((
            screen,
            fdf,
            label.into(),
            std::sync::Arc::clone(&preview),
            key,
        ));
        (pointer, preview)
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pending_candidate_fresh_single_and_main_consume_exact_source_before_options() {
        use crate::menu_screens::Screen;
        let mut world = World::new();
        world.insert_resource(Launcher::test_source("synthetic-source-A".into(), true));
        assert!(matches!(
            world.resource::<Launcher>().mode.addon,
            Addon::Tft
        ));
        world.insert_resource(MenuArtCache::default());
        world.init_resource::<crate::menu_screens::Navigation>();
        for (screen, label) in [
            (Screen::SinglePlayer, "ADMITTED_SINGLE"),
            (Screen::Main, "ADMITTED_MAIN"),
        ] {
            let key = menu_source_key(
                world.resource::<Launcher>(),
                world.resource::<MenuArtCache>().revision,
            );
            assert!(
                !world.resource::<MenuArtCache>().preview.matches(&key),
                "this gate must precede Options discovery"
            );
            let (pointer, preview) = stage_pending_source(
                &mut world.resource_mut::<MenuArtCache>(),
                screen,
                label,
                key,
            );
            world
                .resource_mut::<crate::menu_screens::Navigation>()
                .screen = screen;
            world.run_system_once(build_control_layer).unwrap();
            world.flush();
            let cache = world.resource::<MenuArtCache>();
            assert_eq!(cache.screen, screen);
            assert!(cache.pending_fdf.is_none());
            assert_eq!(
                cache.fdf.as_ref().unwrap().frames().as_ptr(),
                pointer,
                "exact admitted FDF must move, not be reread"
            );
            assert_eq!(cache.main_menu.as_deref(), Some(label));
            assert!(std::sync::Arc::ptr_eq(&cache.preview, &preview));
            assert!(!cache.fdf_failed && !cache.native_loaded);
            assert!(
                cache.fonts.is_empty()
                    && cache.skin.is_none()
                    && cache.problems.is_empty()
                    && cache.templates.is_none()
                    && cache.install.is_none()
                    && cache.selection.is_none()
            );
            assert_eq!(
                world.resource::<crate::menu_screens::Navigation>().built,
                Some(screen)
            );
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pending_candidate_stale_source_mode_or_generation_keeps_displayed_choice() {
        use crate::menu_screens::Screen;
        for changed in ["source", "mode", "generation"] {
            let mut world = World::new();
            world.insert_resource(Launcher::test_source("synthetic-source-A".into(), true));
            let old_fdf =
                crate::fdf::Fdf::parse("Frame \"FRAME\" \"DISPLAYED_MAIN\" {\n}\n").unwrap();
            let old_pointer = old_fdf.frames().as_ptr();
            world.insert_resource(MenuArtCache {
                fdf: Some(old_fdf),
                main_menu: Some("DISPLAYED_MAIN".into()),
                native_loaded: true,
                fdf_failed: true,
                ..default()
            });
            let old_preview = std::sync::Arc::clone(&world.resource::<MenuArtCache>().preview);
            let key = menu_source_key(
                world.resource::<Launcher>(),
                world.resource::<MenuArtCache>().revision,
            );
            stage_pending_source(
                &mut world.resource_mut::<MenuArtCache>(),
                Screen::SinglePlayer,
                "STALE_SINGLE",
                key,
            );
            let mut navigation = crate::menu_screens::Navigation {
                built: Some(Screen::Main),
                screen: Screen::Main,
                ..default()
            };
            navigation
                .draft
                .values
                .insert("MusicVolumeSlider".into(), 37.0);
            world.insert_resource(navigation);
            let root = world.spawn((Node::default(), ControlRoot)).id();
            let child = world.spawn(Node::default()).id();
            world.entity_mut(root).add_child(child);
            // Before the outgoing owner changes, Death keeps the admitted target pending.
            world.run_system_once(build_control_layer).unwrap();
            world.flush();
            assert!(world.resource::<MenuArtCache>().pending_fdf.is_some());
            world
                .resource_mut::<crate::menu_screens::Navigation>()
                .screen = Screen::SinglePlayer;
            match changed {
                "source" => world.resource_mut::<Launcher>().source = "synthetic-source-B".into(),
                "mode" => world.resource_mut::<Launcher>().mode.addon = Addon::Roc,
                _ => world.resource_mut::<MenuArtCache>().revision += 1,
            }
            world.run_system_once(build_control_layer).unwrap();
            world.flush();
            let cache = world.resource::<MenuArtCache>();
            assert_eq!(cache.screen, Screen::Main);
            assert!(cache.pending_fdf.is_some());
            assert_eq!(cache.fdf.as_ref().unwrap().frames().as_ptr(), old_pointer);
            assert_eq!(cache.main_menu.as_deref(), Some("DISPLAYED_MAIN"));
            assert!(std::sync::Arc::ptr_eq(&cache.preview, &old_preview));
            assert!(cache.native_loaded && cache.fdf_failed);
            let navigation = world.resource::<crate::menu_screens::Navigation>();
            assert_eq!(navigation.built, Some(Screen::Main));
            assert_eq!(navigation.draft.values["MusicVolumeSlider"], 37.0);
            assert!(
                world.get_entity(child).is_ok(),
                "stale admission must not clear the old control tree"
            );
        }
    }
}

#[cfg(test)]
#[path = "settings_cog_tests.rs"]
mod settings_cog_tests;

#[cfg(test)]
mod fade_tests {
    use super::*;
    use crate::menu_screens::{Navigation, Screen};
    use bevy::ecs::system::RunSystemOnce;

    fn world() -> World {
        let mut world = World::new();
        let launcher = Launcher::default();
        let mut fade = crate::menu_fade::tests::fade();
        fade.source_key = menu_source_key(&launcher, 0);
        fade.wait_for_panels = false;
        world.insert_resource(launcher);
        world.insert_resource(fade);
        world.insert_resource(Navigation {
            screen: Screen::SinglePlayer,
            transition_active: true,
            ..default()
        });
        world.insert_resource(MenuArtCache {
            screen: Screen::SinglePlayer,
            ..default()
        });
        world.init_resource::<SceneLoad>();
        world.init_resource::<Time<Real>>();
        world.init_resource::<Assets<MenuMaterial>>();
        world.spawn(crate::menu_fade::FadeEntity);
        world
    }

    fn tick(world: &mut World, milliseconds: u64) {
        world
            .resource_mut::<Time<Real>>()
            .advance_by(std::time::Duration::from_millis(milliseconds));
        world.run_system_once(advance_menu_fade).unwrap();
        world.flush();
    }

    #[test]
    fn destination_changes_only_at_black_and_loading_does_not_consume_reveal() {
        let mut world = world();
        tick(&mut world, 119);
        assert_eq!(world.resource::<Navigation>().screen, Screen::SinglePlayer);
        tick(&mut world, 1);
        assert_eq!(world.resource::<Navigation>().screen, Screen::Campaign);
        tick(&mut world, 9000);
        assert_eq!(
            world.resource::<crate::menu_fade::Fade>().stage,
            crate::menu_fade::Stage::Loading
        );
        assert!(world.resource::<Navigation>().transition_active);
        world.resource_mut::<MenuArtCache>().screen = Screen::Campaign;
        world.resource_mut::<SceneLoad>().finished = true;
        tick(&mut world, 9000);
        assert_eq!(
            world.resource::<crate::menu_fade::Fade>().stage,
            crate::menu_fade::Stage::Revealing
        );
        world
            .resource_mut::<Navigation>()
            .open(Screen::SinglePlayer);
        assert!(world.resource::<Navigation>().requested.is_none());
        tick(&mut world, 39);
        assert!(world.contains_resource::<crate::menu_fade::Fade>());
        tick(&mut world, 1);
        assert!(!world.contains_resource::<crate::menu_fade::Fade>());
        assert!(!world.resource::<Navigation>().transition_active);
        assert_eq!(
            world
                .query_filtered::<Entity, With<crate::menu_fade::FadeEntity>>()
                .iter(&world)
                .count(),
            0
        );
    }

    #[test]
    fn changed_source_cancels_the_overlay_and_unlocks_the_menu() {
        let mut world = world();
        world.resource_mut::<MenuArtCache>().revision = 1;
        tick(&mut world, 10);
        assert!(!world.contains_resource::<crate::menu_fade::Fade>());
        assert!(!world.resource::<Navigation>().transition_active);
        assert!(
            world
                .resource::<Navigation>()
                .notice
                .contains("source selection changed")
        );
        assert_eq!(
            world
                .query_filtered::<Entity, With<crate::menu_fade::FadeEntity>>()
                .iter(&world)
                .count(),
            0
        );
    }
}

#[cfg(test)]
#[path = "resolution_popup_tests.rs"]
mod resolution_popup_tests;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod lighting_source_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    #[ignore = "requires explicit original MPQ fixture directory without its client image"]
    fn missing_lighting_image_reports_failure_and_keeps_independent_panels() {
        let path = std::env::var("PCX_LIGHTING_MISSING_CLIENT_FIXTURE")
            .expect("PCX_LIGHTING_MISSING_CLIENT_FIXTURE");
        assert!(
            !std::path::Path::new(&path)
                .join("Warcraft III.exe")
                .exists()
        );
        let mut world = World::new();
        world.insert_resource(Launcher::test_source(path, true));
        world.insert_resource(SceneLoad::default());
        world.insert_resource(crate::menu_screens::Navigation::default());
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(Assets::<MenuMaterial>::default());
        world.insert_resource(Assets::<crate::mainmenu_scene::ParticleMaterial>::default());
        world.insert_resource(Assets::<Image>::default());
        world.spawn(MenuLayer);
        world.run_system_once(initialize_menu_scene).unwrap();
        world.flush();
        assert!(!world.contains_resource::<crate::mainmenu_scene::MainMenuScene>());
        assert!(
            world.contains_resource::<crate::menu_sprites::MenuPanels>(),
            "independent authored panel models must remain usable"
        );
        assert!(
            !world
                .resource::<crate::menu_screens::Navigation>()
                .notice
                .is_empty()
        );
        assert!(world.resource::<SceneLoad>().finished);
    }
}

#[cfg(test)]
mod notice_scope_tests {
    use super::*;
    use crate::menu_screens::{Navigation, Page, Screen};
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn passive_display_guidance_requires_resolution_inspection_and_keeps_errors() {
        let mut world = World::new();
        world.insert_resource(Navigation {
            display_notice: "Render sizes only".into(),
            ..default()
        });
        world.insert_resource(MenuArtCache::default());
        world.insert_resource(Assets::<Image>::default());
        let label = world.spawn((Text::new("stale"), MenuNotice)).id();
        let resolution = world
            .spawn((
                crate::glue_menu::GlueButton {
                    frame: "ResolutionMenu".into(),
                    shortcut: None,
                    pushed_text_offset: None,
                },
                Hovered(false),
            ))
            .id();
        let update = |world: &mut World| {
            world.run_system_once(update_menu_notice).unwrap();
            world.flush();
            world.get::<Text>(label).unwrap().0.clone()
        };
        assert_eq!(update(&mut world), "");
        world.resource_mut::<Navigation>().screen = Screen::Options(Page::Video);
        assert_eq!(update(&mut world), "");
        world.entity_mut(resolution).insert(Hovered(true));
        assert_eq!(update(&mut world), "Render sizes only");
        world.resource_mut::<Navigation>().screen = Screen::Main;
        assert_eq!(update(&mut world), "");
        world.entity_mut(resolution).insert(Hovered(false));
        world.resource_mut::<Navigation>().screen = Screen::Options(Page::Video);
        let mut focus = bevy::input_focus::InputFocus::default();
        focus.set(resolution, bevy::input_focus::FocusCause::Navigated);
        world.insert_resource(focus);
        world.insert_resource(bevy::input_focus::InputFocusVisible(true));
        assert_eq!(update(&mut world), "Render sizes only");
        world.remove_resource::<bevy::input_focus::InputFocusVisible>();
        let popup = world.spawn(ResolutionPopup).id();
        assert_eq!(update(&mut world), "Render sizes only");
        world.despawn(popup);
        world.resource_mut::<Navigation>().notice = "Apply failed".into();
        world.resource_mut::<Navigation>().screen = Screen::Main;
        assert_eq!(update(&mut world), "Apply failed");
    }

    #[test]
    fn roc_skirmish_relocation_keeps_row4_frame_and_drops_row5_frame() {
        let rect = |bottom: f32, width: f32, height: f32| crate::fdf::Rect {
            left: 0.56 - (width - 0.16) * 0.5,
            bottom,
            width,
            height,
        };
        let empty_backdrop = || {
            crate::glue_menu::Kind::Backdrop(crate::glue_menu::Backdrop {
                background: None,
                tile: false,
                background_size: None,
                mirrored: false,
                inset: None,
                edge: None,
            })
        };
        let empty_button = || {
            crate::glue_menu::Kind::Button(Box::new(crate::glue_menu::Button {
                normal: None,
                pushed: None,
                disabled: None,
                mouse_over: None,
                text: None,
                pushed_text_offset: None,
                shortcut: None,
            }))
        };
        let row4_slot = rect(0.30, 0.16, 0.036);
        let row5_slot = rect(0.24, 0.16, 0.036);
        let mut items = vec![
            crate::glue_menu::Item {
                frame: "SinglePlayerPanelBackdrop".into(),
                rect: crate::fdf::Rect {
                    left: 0.52,
                    bottom: 0.14,
                    width: 0.24,
                    height: 0.36,
                },
                kind: empty_backdrop(),
            },
            crate::glue_menu::Item {
                frame: "CustomCampaignBackdrop".into(),
                rect: rect(0.275, 0.22, 0.085),
                kind: empty_backdrop(),
            },
            crate::glue_menu::Item {
                frame: "CustomCampaignButton".into(),
                rect: row4_slot,
                kind: empty_button(),
            },
            crate::glue_menu::Item {
                frame: "SkirmishBackdrop".into(),
                rect: rect(0.215, 0.22, 0.085),
                kind: empty_backdrop(),
            },
            crate::glue_menu::Item {
                frame: "SkirmishButton".into(),
                rect: row5_slot,
                kind: empty_button(),
            },
        ];
        assert_eq!(relocate_skirmish_for_roc(&mut items), Some(row4_slot));
        let names: Vec<&str> = items.iter().map(|item| item.frame.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "SinglePlayerPanelBackdrop",
                "CustomCampaignBackdrop",
                "SkirmishButton",
            ]
        );
        let skirmish = items
            .iter()
            .find(|item| item.frame == "SkirmishButton")
            .unwrap();
        assert_eq!(skirmish.rect, row4_slot);
    }

    #[test]
    fn parse_port_default_accepts_digits_up_to_five_and_refuses_invalid() {
        assert_eq!(parse_port_default(b"6112"), Ok("6112".into()));
        assert_eq!(parse_port_default(b"1"), Ok("1".into()));
        assert_eq!(parse_port_default(b"65535"), Ok("65535".into()));
        assert!(parse_port_default(b"").is_err());
        assert!(parse_port_default(b"655350").is_err());
        assert!(parse_port_default(b"61a2").is_err());
    }

    #[test]
    fn spaced_menu_text_does_not_clamp_word_boundary_width() {
        let nowrap = TextLayout::new(bevy::text::Justify::Left, bevy::text::LineBreak::NoWrap);
        let word_boundary = TextLayout::new(
            bevy::text::Justify::Left,
            bevy::text::LineBreak::WordBoundary,
        );
        assert!(should_clamp_spaced_text_width(None));
        assert!(should_clamp_spaced_text_width(Some(&nowrap)));
        assert!(!should_clamp_spaced_text_width(Some(&word_boundary)));
    }

    #[test]
    #[cfg(feature = "test-fixtures")]
    fn menu_actions_allowed_only_when_hidden_or_in_game_options_open() {
        let mut world = World::new();
        assert!(world.run_system_once(menu_actions_allowed).unwrap());
        world.insert_resource(
            peacecraft3::campaign_camera::CampaignCamera::active_for_test(Entity::PLACEHOLDER),
        );
        world.insert_resource(crate::campaign_in_game_options::InGameOptionsRoute::default());
        assert!(!world.run_system_once(menu_actions_allowed).unwrap());
        // Open route without paused campaign menu_open stays blocked.
        world
            .resource_mut::<crate::campaign_in_game_options::InGameOptionsRoute>()
            .state = crate::campaign_in_game_options::InGameRoute::Options;
        assert!(!world.run_system_once(menu_actions_allowed).unwrap());
        // Active + menu_open + route open allows Options interaction.
        world
            .resource_mut::<peacecraft3::campaign_camera::CampaignCamera>()
            .set_menu_open(true);
        assert!(world.run_system_once(menu_actions_allowed).unwrap());
    }
}
