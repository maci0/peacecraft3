//! Optional screen-space diagnostics; timing is observational, not a test gate.
use std::fmt::Write;

use bevy::{
    camera::visibility::RenderLayers,
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin},
    prelude::*,
};

#[path = "performance_debug.rs"]
mod debug;
pub use debug::DebugOverlay;

#[path = "performance_history.rs"]
mod history;
use history::{History, PacingTier, SAMPLES as GRAPH_SAMPLES, TARGET_60_MS, TARGET_120_MS};

/// Dark panels with gold trim, after the launcher.
const PANEL_BG: Color = Color::srgba(0.035, 0.043, 0.055, 0.88);
const PANEL_BORDER: Color = Color::srgba(0.60, 0.52, 0.35, 0.70);
const PANEL_ACCENT_TOP: Color = Color::srgba(0.99, 0.83, 0.07, 0.88);
const CARD_BG: Color = Color::srgba(0.06, 0.072, 0.092, 0.78);
const CARD_BORDER: Color = Color::srgba(0.60, 0.52, 0.35, 0.32);
const DIVIDER: Color = Color::srgba(0.60, 0.52, 0.35, 0.28);
const GOLD_TEXT: Color = Color::srgb(0.99, 0.83, 0.07);
const PARCHMENT_TEXT: Color = Color::srgb(0.96, 0.93, 0.84);
const MUTED_TEXT: Color = Color::srgb(0.72, 0.66, 0.53);
const KEYCAP_BG: Color = Color::srgba(0.11, 0.125, 0.15, 0.90);

fn tier_accent(tier: PacingTier) -> Color {
    match tier {
        PacingTier::Fps120 => Color::srgb(0.20, 0.83, 0.60),
        PacingTier::Fps60 => GOLD_TEXT,
        PacingTier::Fps30 => Color::srgb(0.98, 0.57, 0.24),
        PacingTier::Below30 => Color::srgb(0.97, 0.44, 0.44),
    }
}

fn tier_bar_fill(tier: PacingTier) -> Color {
    match tier {
        PacingTier::Fps120 => Color::srgba(0.20, 0.83, 0.60, 0.24),
        PacingTier::Fps60 => Color::srgba(0.99, 0.83, 0.07, 0.22),
        PacingTier::Fps30 => Color::srgba(0.98, 0.57, 0.24, 0.28),
        PacingTier::Below30 => Color::srgba(0.97, 0.44, 0.44, 0.34),
    }
}

fn tier_pill_bg(tier: PacingTier) -> Color {
    match tier {
        PacingTier::Fps120 => Color::srgba(0.20, 0.83, 0.60, 0.16),
        PacingTier::Fps60 => Color::srgba(0.99, 0.83, 0.07, 0.15),
        PacingTier::Fps30 => Color::srgba(0.98, 0.57, 0.24, 0.18),
        PacingTier::Below30 => Color::srgba(0.97, 0.44, 0.44, 0.22),
    }
}

/// Shows and hides the FPS overlay. F8 is the original client's idle-worker key
/// (`docs/re-notes/input-camera.md`), so the overlay does not use it; the original
/// binds nothing to F6 in the camera and selection handlers audited.
const FPS_KEY: KeyCode = KeyCode::F6;

pub struct PerformanceOverlayPlugin;

impl Plugin for PerformanceOverlayPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<FrameTimeDiagnosticsPlugin>() {
            app.add_plugins(FrameTimeDiagnosticsPlugin::default());
        }
        app.init_resource::<OverlayState>()
            .init_resource::<DebugOverlay>()
            .add_systems(Startup, setup)
            .add_systems(Update, (toggle, refresh, debug::refresh).chain())
            .add_systems(PostUpdate, fit_debug.after(bevy::ui::UiSystems::Layout));
        #[cfg(feature = "profile-gpu")]
        {
            // GPU diagnostics are keyed to the adapter that answered; log it
            // once so a diagnostic log can be told from another device/driver.
            app.add_systems(Startup, log_adapter_identity);
            app.add_plugins((
                bevy::render::diagnostic::RenderDiagnosticsPlugin,
                bevy::diagnostic::LogDiagnosticsPlugin::default(),
            ));
        }
    }
}

#[derive(Resource)]
struct OverlayState {
    visible: bool,
    refresh: Timer,
    history: History,
}

impl Default for OverlayState {
    fn default() -> Self {
        Self {
            visible: false,
            refresh: Timer::from_seconds(0.25, TimerMode::Repeating),
            history: History::default(),
        }
    }
}

#[cfg(feature = "profile-gpu")]
fn log_adapter_identity(adapter: Option<Res<bevy::render::renderer::RenderAdapterInfo>>) {
    // This line keys timings to device and driver only. It does not read
    // clocks and must not claim a clock level: read one before and after a
    // GPU comparison and record it beside the figures instead.
    match adapter {
        Some(info) => {
            bevy::log::info!(
                "gpu-diagnostics adapter: name={} backend={:?} device_type={:?} driver={} driver_info={} pci={} clocks=not-read",
                info.name,
                info.backend,
                info.device_type,
                info.driver,
                info.driver_info,
                info.device_pci_bus_id,
            );
        }
        None => {
            bevy::log::warn!(
                "gpu-diagnostics enabled but no render adapter reported; timings are unkeyed clocks=not-read"
            );
        }
    }
}

#[derive(Component)]
struct OverlayCamera;
#[derive(Component)]
struct OverlayRoot;
#[derive(Component)]
enum TelemetryText {
    HeroFps,
    Counter,
    Badge,
    Stat(usize),
    GraphLabel,
}
#[derive(Component)]
struct StatusBadge;
#[derive(Component)]
struct BudgetFillBar;
#[derive(Component)]
struct GraphBar {
    index: usize,
    tier: Option<PacingTier>,
}
#[derive(Component)]
struct TargetLine {
    ms: f64,
}
#[derive(Component)]
struct LiveMarker;
#[derive(Component)]
struct DebugRoot;

type OverlayPanels<'w, 's> = Query<
    'w,
    's,
    (&'static mut Visibility, &'static mut Node, Has<DebugRoot>),
    Or<(With<OverlayRoot>, With<DebugRoot>)>,
>;
type TelemetryTextQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static TelemetryText,
        &'static mut Text,
        &'static mut TextColor,
    ),
>;
type BadgeQuery<'w, 's> = Query<
    'w,
    's,
    (&'static mut BackgroundColor, &'static mut BorderColor),
    (With<StatusBadge>, Without<GraphBar>, Without<BudgetFillBar>),
>;
type BudgetBarQuery<'w, 's> = Query<
    'w,
    's,
    (&'static mut Node, &'static mut BackgroundColor),
    (
        With<BudgetFillBar>,
        Without<GraphBar>,
        Without<LiveMarker>,
        Without<TargetLine>,
        Without<StatusBadge>,
    ),
>;
type GraphBarQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static mut GraphBar,
        &'static mut Node,
        &'static mut BackgroundColor,
        &'static mut BorderColor,
    ),
    (
        Without<LiveMarker>,
        Without<TargetLine>,
        Without<BudgetFillBar>,
        Without<StatusBadge>,
    ),
>;
type TargetLineQuery<'w, 's> = Query<
    'w,
    's,
    (&'static TargetLine, &'static mut Node),
    (
        Without<GraphBar>,
        Without<LiveMarker>,
        Without<BudgetFillBar>,
    ),
>;
type MarkerQuery<'w, 's> = Query<
    'w,
    's,
    &'static mut Node,
    (
        With<LiveMarker>,
        Without<GraphBar>,
        Without<TargetLine>,
        Without<BudgetFillBar>,
    ),
>;

fn panel() -> Node {
    Node {
        display: Display::None,
        width: Val::Rem(21.5),
        max_width: Val::Percent(100.0),
        min_width: Val::Px(0.0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        padding: UiRect::all(Val::Rem(0.7)),
        border: UiRect {
            left: Val::Px(1.0),
            right: Val::Px(1.0),
            top: Val::Px(2.0),
            bottom: Val::Px(1.0),
        },
        border_radius: BorderRadius::all(Val::Px(4.0)),
        row_gap: Val::Rem(0.45),
        ..default()
    }
}

fn panel_border_color() -> BorderColor {
    BorderColor {
        top: PANEL_ACCENT_TOP,
        right: PANEL_BORDER,
        bottom: PANEL_BORDER,
        left: PANEL_BORDER,
    }
}

fn setup(mut commands: Commands) {
    let camera = commands
        .spawn((
            // 2D cameras on one window share a depth buffer whatever their sample
            // counts, which fails validation next to a multisampled one.
            Camera3d::default(),
            Tonemapping::None,
            DebandDither::Disabled,
            Camera {
                order: 100,
                clear_color: ClearColorConfig::Custom(Color::NONE),
                output_mode: bevy::camera::CameraOutputMode::Write {
                    blend_state: Some(
                        bevy::render::render_resource::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
                    ),
                    clear_color: ClearColorConfig::None,
                },
                is_active: false,
                ..default()
            },
            // A separate transparent buffer: sharing the multisampled image of the
            // cameras below would replace the interface they drew.
            Msaa::Off,
            // Exclude game meshes; this camera draws only its explicitly targeted UI.
            RenderLayers::layer(31),
            OverlayCamera,
            Name::new("performance-overlay-camera"),
        ))
        .id();
    commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                // Otherwise F7's preferred width widens it past a narrow window.
                min_width: Val::Px(0.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::RowReverse,
                flex_wrap: FlexWrap::Wrap,
                // The right edge in a reversed row, unlike `Start`.
                justify_content: JustifyContent::FlexStart,
                align_items: AlignItems::Start,
                align_content: AlignContent::Start,
                column_gap: Val::Rem(0.5),
                row_gap: Val::Rem(0.5),
                padding: UiRect::all(Val::Rem(0.5)),
                ..default()
            },
            UiTargetCamera(camera),
            GlobalZIndex(i32::MAX),
            Pickable::IGNORE,
            Name::new("performance-overlay"),
        ))
        .with_children(|root| {
            root.spawn((
                panel(),
                Visibility::Hidden,
                OverlayRoot,
                BackgroundColor(PANEL_BG),
                panel_border_color(),
                Pickable::IGNORE,
            ))
            .with_children(|panel| {
                panel
                    .spawn((
                        Node {
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            padding: UiRect::bottom(Val::Rem(0.4)),
                            border: UiRect::bottom(Val::Px(1.0)),
                            column_gap: Val::Rem(0.4),
                            ..default()
                        },
                        BorderColor::all(DIVIDER),
                        Pickable::IGNORE,
                    ))
                    .with_children(|row| {
                        row.spawn((
                            Text::new("PERFORMANCE"),
                            TextFont {
                                font_size: bevy::text::FontSize::Rem(0.68),
                                ..default()
                            },
                            TextColor(GOLD_TEXT),
                            Pickable::IGNORE,
                        ));
                        row.spawn((
                            Node {
                                align_items: AlignItems::Center,
                                column_gap: Val::Rem(0.35),
                                ..default()
                            },
                            Pickable::IGNORE,
                        ))
                        .with_children(|right| {
                            right
                                .spawn((
                                    Node {
                                        padding: UiRect::axes(Val::Rem(0.35), Val::Rem(0.1)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                    BackgroundColor(tier_pill_bg(PacingTier::Fps60)),
                                    BorderColor::all(CARD_BORDER),
                                    Pickable::IGNORE,
                                    StatusBadge,
                                ))
                                .with_children(|pill| {
                                    pill.spawn((
                                        Text::new("SAMPLING"),
                                        TextFont {
                                            font_size: bevy::text::FontSize::Rem(0.56),
                                            ..default()
                                        },
                                        TextColor(MUTED_TEXT),
                                        Pickable::IGNORE,
                                        TelemetryText::Badge,
                                    ));
                                });
                            right
                                .spawn((
                                    Node {
                                        padding: UiRect::axes(Val::Rem(0.3), Val::Rem(0.1)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                    BackgroundColor(KEYCAP_BG),
                                    BorderColor::all(CARD_BORDER),
                                    Pickable::IGNORE,
                                ))
                                .with_children(|keycap| {
                                    keycap.spawn((
                                        Text::new(format!("{FPS_KEY:?}")),
                                        TextFont {
                                            font_size: bevy::text::FontSize::Rem(0.56),
                                            ..default()
                                        },
                                        TextColor(PARCHMENT_TEXT),
                                        Pickable::IGNORE,
                                    ));
                                });
                        });
                    });

                panel
                    .spawn((
                        Node {
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Baseline,
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|row| {
                        row.spawn((
                            Text::new("-- FPS"),
                            TextFont {
                                font_size: bevy::text::FontSize::Rem(1.45),
                                ..default()
                            },
                            TextColor(PARCHMENT_TEXT),
                            TextShadow {
                                offset: Vec2::splat(1.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                            TelemetryText::HeroFps,
                        ));
                        row.spawn((
                            Text::new("- ms\n60fps budget -%"),
                            TextLayout::justify(Justify::Right),
                            TextFont {
                                font_size: bevy::text::FontSize::Rem(0.72),
                                ..default()
                            },
                            TextColor(MUTED_TEXT),
                            TextShadow {
                                offset: Vec2::splat(1.0),
                                ..default()
                            },
                            Pickable::IGNORE,
                            TelemetryText::Counter,
                        ));
                    });

                // Share of the 60 FPS frame budget in use.
                panel
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Px(4.0),
                            border_radius: BorderRadius::all(Val::Px(2.0)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.45)),
                        Pickable::IGNORE,
                    ))
                    .with_children(|track| {
                        track.spawn((
                            Node {
                                width: Val::Percent(0.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                            BackgroundColor(GOLD_TEXT),
                            Pickable::IGNORE,
                            BudgetFillBar,
                        ));
                    });

                // In the order of `TelemetryText::Stat`.
                panel
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            column_gap: Val::Rem(0.3),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|strip| {
                        for (index, label) in ["1% LOW", "P95", "JITTER", "PEAK"].iter().enumerate()
                        {
                            strip
                                .spawn((
                                    Node {
                                        flex_grow: 1.0,
                                        flex_basis: Val::Px(0.0),
                                        flex_direction: FlexDirection::Column,
                                        padding: UiRect::axes(Val::Rem(0.3), Val::Rem(0.25)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        row_gap: Val::Px(2.0),
                                        ..default()
                                    },
                                    BackgroundColor(CARD_BG),
                                    BorderColor::all(CARD_BORDER),
                                    Pickable::IGNORE,
                                ))
                                .with_children(|cell| {
                                    cell.spawn((
                                        Text::new(*label),
                                        TextFont {
                                            font_size: bevy::text::FontSize::Rem(0.52),
                                            ..default()
                                        },
                                        TextColor(MUTED_TEXT),
                                        Pickable::IGNORE,
                                    ));
                                    cell.spawn((
                                        Text::new("-"),
                                        TextFont {
                                            font_size: bevy::text::FontSize::Rem(0.72),
                                            ..default()
                                        },
                                        TextColor(PARCHMENT_TEXT),
                                        Pickable::IGNORE,
                                        TelemetryText::Stat(index),
                                    ));
                                });
                        }
                    });

                panel.spawn((
                    Text::new("Frame-time history unavailable"),
                    TextFont {
                        font_size: bevy::text::FontSize::Rem(0.58),
                        ..default()
                    },
                    TextColor(MUTED_TEXT),
                    Pickable::IGNORE,
                    TelemetryText::GraphLabel,
                ));

                // Frame-time history, coloured by tier.
                panel
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            height: Val::Rem(3.6),
                            align_items: AlignItems::End,
                            border: UiRect::all(Val::Px(1.0)),
                            border_radius: BorderRadius::all(Val::Px(3.0)),
                            overflow: Overflow::clip(),
                            ..default()
                        },
                        BackgroundColor(Color::srgba(0.015, 0.02, 0.028, 0.72)),
                        BorderColor::all(CARD_BORDER),
                        Pickable::IGNORE,
                    ))
                    .with_children(|graph| {
                        for top in [25.0, 50.0, 75.0] {
                            graph.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    top: Val::Percent(top),
                                    width: Val::Percent(100.0),
                                    height: Val::Px(1.0),
                                    ..default()
                                },
                                BackgroundColor(Color::srgba(0.60, 0.52, 0.35, 0.12)),
                                Pickable::IGNORE,
                            ));
                        }
                        for (ms, color) in [
                            (TARGET_120_MS, Color::srgba(0.20, 0.83, 0.60, 0.42)),
                            (TARGET_60_MS, Color::srgba(0.99, 0.83, 0.07, 0.50)),
                        ] {
                            graph.spawn((
                                Node {
                                    position_type: PositionType::Absolute,
                                    bottom: Val::Percent(0.0),
                                    width: Val::Percent(100.0),
                                    height: Val::Px(1.0),
                                    display: Display::None,
                                    ..default()
                                },
                                BackgroundColor(color),
                                Pickable::IGNORE,
                                TargetLine { ms },
                            ));
                        }
                        for index in 0..GRAPH_SAMPLES {
                            graph.spawn((
                                Node {
                                    flex_basis: Val::Px(0.0),
                                    flex_grow: 1.0,
                                    min_width: Val::Px(0.0),
                                    height: Val::Percent(0.0),
                                    border: UiRect::top(Val::Px(1.5)),
                                    ..default()
                                },
                                BackgroundColor(tier_bar_fill(PacingTier::Fps60)),
                                BorderColor::all(tier_accent(PacingTier::Fps60)),
                                Pickable::IGNORE,
                                GraphBar { index, tier: None },
                            ));
                        }
                        graph.spawn((
                            Node {
                                position_type: PositionType::Absolute,
                                right: Val::Px(0.0),
                                bottom: Val::Percent(0.0),
                                width: Val::Px(5.0),
                                height: Val::Px(2.0),
                                margin: UiRect::bottom(Val::Px(-1.0)),
                                ..default()
                            },
                            BackgroundColor(PARCHMENT_TEXT),
                            Pickable::IGNORE,
                            LiveMarker,
                        ));
                    });
            });
            root.spawn((
                Node {
                    width: Val::Rem(35.0),
                    max_width: Val::Percent(100.0),
                    flex_shrink: 0.0,
                    margin: UiRect::right(Val::Auto),
                    max_height: Val::Vh(95.0),
                    overflow: Overflow::scroll_y(),
                    ..panel()
                },
                Visibility::Hidden,
                DebugRoot,
                ScrollPosition::default(),
                BackgroundColor(PANEL_BG),
                panel_border_color(),
                Pickable::IGNORE,
            ))
            .with_children(|panel| {
                panel
                    .spawn((
                        Node {
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            padding: UiRect::bottom(Val::Rem(0.4)),
                            border: UiRect::bottom(Val::Px(1.0)),
                            ..default()
                        },
                        BorderColor::all(DIVIDER),
                        Pickable::IGNORE,
                    ))
                    .with_children(|row| {
                        row.spawn((
                            Text::new("RENDERER / WORLD"),
                            TextFont {
                                font_size: bevy::text::FontSize::Rem(0.68),
                                ..default()
                            },
                            TextColor(GOLD_TEXT),
                            Pickable::IGNORE,
                        ));
                        row.spawn((
                            Node {
                                padding: UiRect::axes(Val::Rem(0.35), Val::Rem(0.1)),
                                border: UiRect::all(Val::Px(1.0)),
                                border_radius: BorderRadius::all(Val::Px(3.0)),
                                ..default()
                            },
                            BackgroundColor(KEYCAP_BG),
                            BorderColor::all(CARD_BORDER),
                            Pickable::IGNORE,
                        ))
                        .with_children(|keycap| {
                            keycap.spawn((
                                Text::new("F7 | PgUp / PgDn"),
                                TextFont {
                                    font_size: bevy::text::FontSize::Rem(0.56),
                                    ..default()
                                },
                                TextColor(PARCHMENT_TEXT),
                                Pickable::IGNORE,
                            ));
                        });
                    });
                panel
                    .spawn((
                        Node {
                            width: Val::Percent(100.0),
                            min_width: Val::Px(0.0),
                            flex_wrap: FlexWrap::Wrap,
                            column_gap: Val::Rem(0.5),
                            row_gap: Val::Rem(0.5),
                            ..default()
                        },
                        Pickable::IGNORE,
                    ))
                    .with_children(|sections| {
                        for (index, title) in debug::SECTIONS.iter().enumerate() {
                            sections
                                .spawn((
                                    Node {
                                        flex_basis: Val::Rem(15.5),
                                        flex_grow: 1.0,
                                        min_width: Val::Px(0.0),
                                        padding: UiRect::all(Val::Rem(0.45)),
                                        border: UiRect::all(Val::Px(1.0)),
                                        border_radius: BorderRadius::all(Val::Px(3.0)),
                                        ..default()
                                    },
                                    BackgroundColor(CARD_BG),
                                    BorderColor::all(CARD_BORDER),
                                    Text::new(format!("{title}\n")),
                                    TextFont {
                                        font_size: bevy::text::FontSize::Rem(0.64),
                                        ..default()
                                    },
                                    TextColor(GOLD_TEXT),
                                    TextShadow {
                                        offset: Vec2::splat(1.0),
                                        ..default()
                                    },
                                    Pickable::IGNORE,
                                ))
                                .with_children(|section| {
                                    section.spawn((
                                        TextSpan::new("Unavailable"),
                                        TextFont {
                                            font_size: bevy::text::FontSize::Rem(0.66),
                                            ..default()
                                        },
                                        TextColor(PARCHMENT_TEXT),
                                        debug::DebugText(index),
                                    ));
                                });
                        }
                    });
            });
        });
}

fn fit_debug(
    debug: Res<DebugOverlay>,
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    mut panels: Query<
        (
            &ComputedNode,
            &UiGlobalTransform,
            &mut Node,
            &mut ScrollPosition,
        ),
        With<DebugRoot>,
    >,
) {
    if !debug.visible {
        return;
    }
    let Ok(window) = windows.single() else { return };
    for (computed, transform, mut node, mut scroll) in &mut panels {
        let top = transform.to_scale_angle_translation().2.y - computed.size().y * 0.5;
        let scale = computed.inverse_scale_factor();
        // Bound against the actual viewport even when the flex row wraps.
        let width = Val::Px((window.physical_width() as f32 * scale - 20.0).max(0.0));
        if node.max_width != width {
            node.max_width = width;
        }
        // Wrapped F7 uses only the space below the FPS overlay; keyboard paging keeps every row reachable.
        let height = ((window.physical_height() as f32 - top) * scale - 10.0).max(0.0);
        let limit = Val::Px(height);
        if node.max_height != limit {
            node.max_height = limit;
        }
        let page = computed.size().y * scale * 0.8;
        if keys.just_pressed(KeyCode::PageDown) {
            let end = ((computed.content_size().y - computed.size().y) * scale).max(0.0);
            scroll.0.y = (scroll.0.y + page).min(end);
        }
        if keys.just_pressed(KeyCode::PageUp) {
            scroll.0.y = (scroll.0.y - page).max(0.0);
        }
    }
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut state: ResMut<OverlayState>,
    mut debug: ResMut<DebugOverlay>,
    mut roots: OverlayPanels,
    mut cameras: Query<&mut Camera, With<OverlayCamera>>,
) {
    if !keys.just_pressed(FPS_KEY) && !keys.just_pressed(KeyCode::F7) {
        return;
    }
    if keys.just_pressed(FPS_KEY) {
        state.visible = !state.visible;
        state.history.clear();
    }
    if keys.just_pressed(KeyCode::F7) {
        debug.visible = !debug.visible;
    }
    let duration = state.refresh.duration();
    state.refresh.set_elapsed(duration);
    for (mut visibility, mut node, is_debug) in &mut roots {
        let visible = if is_debug {
            debug.visible
        } else {
            state.visible
        };
        node.display = if visible {
            Display::Flex
        } else {
            Display::None
        };
        *visibility = if visible {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
    for mut camera in &mut cameras {
        camera.is_active = state.visible || debug.visible;
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct RefreshUi<'w, 's> {
    texts: TelemetryTextQuery<'w, 's>,
    badge: BadgeQuery<'w, 's>,
    budget_bar: BudgetBarQuery<'w, 's>,
    bars: GraphBarQuery<'w, 's>,
    target_lines: TargetLineQuery<'w, 's>,
    marker: MarkerQuery<'w, 's>,
}

/// Returns true when the F6/F7 overlays need a full ECS update to refresh their UI.
pub fn overlay_needs_full_update(world: &World, delta: std::time::Duration) -> bool {
    if world
        .get_resource::<DebugOverlay>()
        .is_some_and(|debug| debug.visible)
    {
        return true;
    }
    world.get_resource::<OverlayState>().is_some_and(|state| {
        state.visible && state.refresh.elapsed() + delta >= state.refresh.duration()
    })
}

/// Records one real-time frame interval into the F6 overlay history during a fast frame.
pub fn record_fast_frame_sample(world: &mut World, delta: std::time::Duration) {
    if let Some(mut state) = world.get_resource_mut::<OverlayState>()
        && state.visible
    {
        let elapsed_ms = delta.as_secs_f64() * 1000.0;
        if !delta.is_zero() && elapsed_ms >= 0.0 {
            let _ = state.history.push(elapsed_ms);
        }
        state.refresh.tick(delta);
    }
}

fn refresh(
    time: Res<Time<Real>>,
    diagnostics: Res<DiagnosticsStore>,
    mut state: ResMut<OverlayState>,
    mut ui: RefreshUi,
) {
    if !state.visible {
        return;
    }
    // Same real-time source as Bevy's frame diagnostic; never sample simulation ticks.
    let elapsed_ms = time.delta_secs_f64() * 1000.0;
    if !time.delta().is_zero() && elapsed_ms >= 0.0 {
        // Non-finite samples are refused by History::push (no zero reading stored).
        let _ = state.history.push(elapsed_ms);
    }
    if !state.refresh.tick(time.delta()).just_finished() {
        return;
    }
    let (heights, raw_ms, ceiling, count) = state.history.graph_with_ms();
    for (mut bar, mut node, mut bg, mut border) in &mut ui.bars {
        let h = Val::Percent(heights[bar.index]);
        if node.height != h {
            node.height = h;
        }
        let ms = raw_ms[bar.index];
        if ms > 0.0 {
            let tier = PacingTier::from_ms(ms);
            if bar.tier != Some(tier) {
                bar.tier = Some(tier);
                *bg = BackgroundColor(tier_bar_fill(tier));
                *border = BorderColor::all(tier_accent(tier));
            }
        }
    }
    for (line, mut node) in &mut ui.target_lines {
        if count > 0 && line.ms < ceiling {
            if node.display != Display::Flex {
                node.display = Display::Flex;
            }
            let b = Val::Percent((line.ms / ceiling * 100.0) as f32);
            if node.bottom != b {
                node.bottom = b;
            }
        } else if node.display != Display::None {
            node.display = Display::None;
        }
    }
    for mut node in &mut ui.marker {
        let b = Val::Percent(heights[GRAPH_SAMPLES - 1]);
        if node.bottom != b {
            node.bottom = b;
        }
    }
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|value| value.smoothed())
        .filter(|value| value.is_finite() && *value >= 0.0);
    let frame_ms = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FRAME_TIME)
        .and_then(|value| value.smoothed())
        .filter(|value| value.is_finite() && *value >= 0.0);
    let tier = frame_ms.map(PacingTier::from_ms);

    let summary = state.history.summary();
    for (kind, mut text, mut color) in &mut ui.texts {
        match *kind {
            TelemetryText::HeroFps => {
                text.0.clear();
                if let Some(fps) = fps {
                    let _ = write!(text.0, "{fps:.1} FPS");
                } else {
                    text.0.push_str("-- FPS");
                }
                color.0 = tier.map_or(PARCHMENT_TEXT, tier_accent);
            }
            TelemetryText::Counter => {
                text.0.clear();
                if let Some(ms) = frame_ms {
                    let pct = (ms / TARGET_60_MS * 100.0).min(999.0);
                    let _ = write!(text.0, "{ms:.2} ms\n60fps budget {pct:.0}%");
                } else {
                    text.0.push_str("- ms\n60fps budget -%");
                }
            }
            TelemetryText::Badge => {
                if let Some(tier) = tier {
                    text.0.clear();
                    text.0.push_str(tier.label());
                    color.0 = tier_accent(tier);
                }
            }
            TelemetryText::Stat(index) => {
                text.0.clear();
                match (index, summary) {
                    (
                        0,
                        Some(history::Summary {
                            one_percent_low_fps: Some(fps),
                            ..
                        }),
                    ) => {
                        let _ = write!(text.0, "{fps:.0}");
                    }
                    (1, Some(s)) => {
                        let _ = write!(text.0, "{:.1}ms", s.p95_ms);
                    }
                    (2, Some(s)) => {
                        let _ = write!(text.0, "{:.2}ms", s.jitter_ms);
                    }
                    (3, Some(s)) => {
                        let _ = write!(text.0, "{:.1}ms", s.peak_ms);
                    }
                    _ => text.0.push('-'),
                }
            }
            TelemetryText::GraphLabel => {
                text.0.clear();
                if count == 0 {
                    text.0.push_str("Frame-time history unavailable");
                } else {
                    let _ = write!(
                        text.0,
                        "{count} frames | 120/60fps lines | 0..{ceiling:.0} ms"
                    );
                }
            }
        }
    }
    if let Some(tier) = tier {
        let accent = tier_accent(tier);
        for (mut bg, mut border) in &mut ui.badge {
            *bg = BackgroundColor(tier_pill_bg(tier));
            *border = BorderColor::all(accent.with_alpha(0.55));
        }
    }
    for (mut node, mut bg) in &mut ui.budget_bar {
        if let Some(ms) = frame_ms {
            let fill = (ms / TARGET_60_MS * 100.0).clamp(0.0, 100.0) as f32;
            node.width = Val::Percent(fill);
            *bg = BackgroundColor(tier.map_or(GOLD_TEXT, tier_accent));
        } else {
            node.width = Val::Percent(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    /// The panels' left, right and top edges, after opening them with `keys`.
    fn open(size: UVec2, keys: &[KeyCode]) -> (App, Vec<[f32; 3]>) {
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
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        resolution: size.into(),
                        ..default()
                    }),
                    ..default()
                })
                .disable::<bevy::log::LogPlugin>()
                .disable::<bevy::winit::WinitPlugin>(),
        )
        .init_resource::<OverlayState>()
        .init_resource::<DebugOverlay>()
        .add_systems(Startup, setup)
        .add_systems(PostUpdate, fit_debug.after(bevy::ui::UiSystems::Layout));
        app.finish();
        app.cleanup();
        app.update();
        for key in keys {
            let world = app.world_mut();
            world.resource_mut::<ButtonInput<KeyCode>>().press(*key);
            world.run_system_once(toggle).unwrap();
            // Paging bounds settle over the next layouts.
            for _ in 0..4 {
                app.update();
            }
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
        }
        let world = app.world_mut();
        let mut edges = Vec::new();
        for (node, place) in world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<OverlayRoot>>()
            .iter(world)
        {
            let (half, centre) = (node.size() / 2.0, place.translation);
            edges.push([centre.x - half.x, centre.x + half.x, centre.y - half.y]);
        }
        for (node, place) in world
            .query_filtered::<(&ComputedNode, &UiGlobalTransform), With<DebugRoot>>()
            .iter(world)
        {
            let (half, centre) = (node.size() / 2.0, place.translation);
            edges.push([centre.x - half.x, centre.x + half.x, centre.y - half.y]);
        }
        (app, edges)
    }

    #[test]
    fn the_overlay_opens_at_the_right_edge_in_its_own_buffer() {
        for size in [UVec2::new(1280, 800), UVec2::new(480, 800)] {
            let right = size.x as f32 - 0.5 * bevy::text::RemSize::default().0;
            let (mut app, alone) = open(size, &[FPS_KEY]);
            let [left, edge, _] = alone[0];
            assert!(edge - left > 100.0, "the panel is laid out");
            assert_eq!(edge, right, "{size}");
            let (_, both) = open(size, &[FPS_KEY, KeyCode::F7]);
            assert_eq!(both[0], alone[0], "F7 must not move F6 at {size}: {both:?}");
            let world = app.world_mut();
            let (camera, msaa) = world
                .query_filtered::<(&Camera, &Msaa), (With<OverlayCamera>, Without<Camera2d>)>()
                .single(world)
                .unwrap();
            // Cameras share an image unless their sample counts differ.
            assert_eq!(*msaa, Msaa::Off);
            assert!(matches!(
                camera.clear_color,
                ClearColorConfig::Custom(Color::NONE)
            ));
        }
    }

    #[test]
    fn wrapped_debug_fits_below_performance_and_pages_without_changing_game_input() {
        let mut world = World::new();
        world.insert_resource(DebugOverlay {
            visible: true,
            ..default()
        });
        world.init_resource::<ButtonInput<KeyCode>>();
        world.spawn((
            Window {
                resolution: (480, 800).into(),
                ..default()
            },
            bevy::window::PrimaryWindow,
        ));
        let panel = world
            .spawn((
                DebugRoot,
                panel(),
                ScrollPosition::default(),
                ComputedNode {
                    size: Vec2::new(440.0, 500.0),
                    content_size: Vec2::new(440.0, 1000.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
                UiGlobalTransform::from(bevy::math::Affine2::from_translation(Vec2::new(
                    230.0, 470.0,
                ))),
            ))
            .id();
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::PageDown);
        world.run_system_once(fit_debug).unwrap();
        assert_eq!(world.get::<Node>(panel).unwrap().max_height, Val::Px(570.0));
        assert_eq!(world.get::<Node>(panel).unwrap().max_width, Val::Px(460.0));
        assert_eq!(world.get::<ScrollPosition>(panel).unwrap().0.y, 400.0);
        world.resource_mut::<ButtonInput<KeyCode>>().reset_all();
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::PageUp);
        world.run_system_once(fit_debug).unwrap();
        assert_eq!(world.get::<ScrollPosition>(panel).unwrap().0.y, 0.0);
        assert!(
            world
                .resource::<ButtonInput<KeyCode>>()
                .just_pressed(KeyCode::PageUp)
        );
    }

    #[test]
    fn f7_and_f8_are_independent_and_share_the_overlay_camera() {
        let mut world = World::new();
        world.init_resource::<OverlayState>();
        world.init_resource::<DebugOverlay>();
        world.init_resource::<ButtonInput<KeyCode>>();
        let performance = world.spawn((OverlayRoot, Visibility::Hidden, panel())).id();
        let debug = world.spawn((DebugRoot, Visibility::Hidden, panel())).id();
        let camera = world
            .spawn((
                OverlayCamera,
                Camera {
                    is_active: false,
                    ..default()
                },
            ))
            .id();
        for (key, fps, debugging) in [
            (KeyCode::F7, false, true),
            (FPS_KEY, true, true),
            (FPS_KEY, false, true),
            (KeyCode::F7, false, false),
        ] {
            world.resource_mut::<ButtonInput<KeyCode>>().reset_all();
            world.resource_mut::<ButtonInput<KeyCode>>().press(key);
            world.run_system_once(toggle).unwrap();
            assert_eq!(
                world.get::<Visibility>(performance),
                Some(&if fps {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                })
            );
            assert_eq!(
                world.get::<Visibility>(debug),
                Some(&if debugging {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                })
            );
            assert_eq!(
                world.get::<Camera>(camera).unwrap().is_active,
                fps || debugging
            );
        }
    }

    #[test]
    fn fps_key_toggles_visibility_and_camera_without_repeating_while_held() {
        let mut world = World::new();
        world.init_resource::<OverlayState>();
        world.init_resource::<DebugOverlay>();
        world.init_resource::<ButtonInput<KeyCode>>();
        let root = world.spawn((OverlayRoot, Visibility::Hidden, panel())).id();
        let camera = world
            .spawn((
                OverlayCamera,
                Camera {
                    is_active: false,
                    ..default()
                },
            ))
            .id();
        world.resource_mut::<ButtonInput<KeyCode>>().press(FPS_KEY);
        world.run_system_once(toggle).unwrap();
        assert_eq!(*world.get::<Visibility>(root).unwrap(), Visibility::Visible);
        assert!(world.get::<Camera>(camera).unwrap().is_active);
        world.resource_mut::<ButtonInput<KeyCode>>().clear();
        world.run_system_once(toggle).unwrap();
        assert!(world.resource::<OverlayState>().visible);
        world
            .resource_mut::<ButtonInput<KeyCode>>()
            .release(FPS_KEY);
        world.resource_mut::<ButtonInput<KeyCode>>().press(FPS_KEY);
        world.run_system_once(toggle).unwrap();
        assert_eq!(*world.get::<Visibility>(root).unwrap(), Visibility::Hidden);
        assert!(!world.get::<Camera>(camera).unwrap().is_active);
    }
}
