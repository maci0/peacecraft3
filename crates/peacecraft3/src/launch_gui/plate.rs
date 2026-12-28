//! The launcher's controls: a forged plate on chains, with one page for each tab.

use super::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;
use bevy::text::FontWeight;
use bevy::ui::{IgnoreScroll, UiTransform, Val2};

/// Seconds for a control to ease into a new state.
const EASE_SECONDS: f32 = 0.14;
/// How far above its place the plate starts, on launch and for a new page.
const DROP_REM: f32 = 34.0;
const PAGE_DROP_REM: f32 = 5.0;
/// After this long the plate's swing is below a pixel and stops.
const DROP_SECONDS: f32 = 1.6;

/// A surface drawn by launcher_forge.wesl; the order is shared with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Plate,
    Bar,
    Gold,
    Stone,
    Well,
    Tab,
    Chain,
}

/// What a surface shows. `dress` eases its material towards this.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Skin {
    pub kind: Kind,
    pub hovered: bool,
    pub selected: bool,
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
}

impl Skin {
    pub(crate) const fn new(kind: Kind) -> Self {
        Self {
            kind,
            hovered: false,
            selected: false,
            pressed: false,
            focused: false,
            disabled: false,
        }
    }

    fn state(self) -> Vec4 {
        Vec4::new(
            f32::from(u8::from(self.hovered)),
            f32::from(u8::from(self.selected)),
            f32::from(u8::from(self.pressed)),
            f32::from(u8::from(self.focused)),
        )
    }
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct ForgeMaterial {
    #[uniform(0)]
    surface: Vec4,
    #[uniform(1)]
    state: Vec4,
}

impl UiMaterial for ForgeMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://peacecraft3/launch_gui/launcher_forge.wesl".into()
    }
}

#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Play,
    #[cfg(not(target_arch = "wasm32"))]
    Campaign,
    Settings,
    Files,
}

impl Page {
    const ALL: &[Self] = &[
        Self::Play,
        #[cfg(not(target_arch = "wasm32"))]
        Self::Campaign,
        Self::Settings,
        Self::Files,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Play => "Play",
            #[cfg(not(target_arch = "wasm32"))]
            Self::Campaign => "Campaign",
            Self::Settings => "Settings",
            Self::Files => "Files",
        }
    }
}

#[derive(Component)]
pub(super) struct PageBody(Page);

/// The hanging part, and the seconds since it was let go.
#[derive(Component)]
pub(super) struct Hanging {
    from: f32,
    age: f32,
}

pub(super) fn install(app: &mut App) {
    bevy::asset::embedded_asset!(app, "launcher_forge.wesl");
    app.add_plugins(UiMaterialPlugin::<ForgeMaterial>::default())
        .init_resource::<Page>()
        .add_systems(
            Update,
            (turn_page, swing, dress)
                .chain()
                .after(super::colour_picks)
                .after(super::apply_clicks)
                .run_if(super::launcher_is_shown),
        );
}

/// Vertical offset, in rem, of a plate that fell `from` rem and swings to rest.
fn hang(from: f32, age: f32) -> f32 {
    if age >= DROP_SECONDS {
        return 0.0;
    }
    -from * (-5.2 * age).exp() * (6.5 * age).cos()
}

pub(super) fn turn_page(
    page: Res<Page>,
    mut bodies: Query<(&PageBody, &mut Node, &mut Visibility)>,
    mut hanging: Query<&mut Hanging>,
    mut panels: Query<&mut ScrollPosition, With<LauncherPanel>>,
) {
    if !page.is_changed() {
        return;
    }
    for (body, mut node, mut visibility) in &mut bodies {
        let shown = body.0 == *page;
        node.display = if shown { Display::Flex } else { Display::None };
        // Tab navigation skips invisible controls, not undisplayed ones.
        visibility.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    if page.is_added() {
        return;
    }
    for mut hanging in &mut hanging {
        *hanging = Hanging {
            from: PAGE_DROP_REM,
            age: 0.0,
        };
    }
    for mut scroll in &mut panels {
        scroll.0.y = 0.0;
    }
}

fn swing(
    time: Res<Time<Real>>,
    motion: Res<ambience::Motion>,
    mut hanging: Query<(&mut Hanging, &mut UiTransform)>,
) {
    for (mut hanging, mut transform) in &mut hanging {
        let offset = if motion.0 {
            // A long first frame must not skip the fall.
            hanging.age += time.delta_secs().min(0.05);
            hang(hanging.from, hanging.age)
        } else {
            0.0
        };
        let translation = Val2::new(Val::ZERO, Val::Rem(offset));
        if transform.translation != translation {
            transform.translation = translation;
        }
    }
}

type DressData = (
    Entity,
    &'static Skin,
    &'static ComputedNode,
    Option<&'static MaterialNode<ForgeMaterial>>,
);

fn dress(
    mut commands: Commands,
    time: Res<Time<Real>>,
    motion: Res<ambience::Motion>,
    rem: Res<bevy::text::RemSize>,
    skins: Query<DressData>,
    mut materials: ResMut<Assets<ForgeMaterial>>,
) {
    for (entity, skin, node, material) in &skins {
        let scale = node.inverse_scale_factor();
        if scale <= 0.0 {
            continue;
        }
        let surface = Vec4::new(
            f32::from(skin.kind as u8),
            rem.0 / scale,
            f32::from(u8::from(motion.0)),
            f32::from(u8::from(skin.disabled)),
        );
        let target = skin.state();
        let Some(material) = material else {
            commands
                .entity(entity)
                .insert(MaterialNode(materials.add(ForgeMaterial {
                    surface,
                    state: target,
                })));
            continue;
        };
        let Some(current) = materials.get(&material.0) else {
            continue;
        };
        let limit = Vec4::splat(if motion.0 {
            time.delta_secs() / EASE_SECONDS
        } else {
            1.0
        });
        let state = current.state + (target - current.state).clamp(-limit, limit);
        // Writing a material uploads it again, so leave settled ones alone.
        if (current.surface, current.state) != (surface, state)
            && let Some(mut material) = materials.get_mut(&material.0)
        {
            material.surface = surface;
            material.state = state;
        }
    }
}

// ------------------------------------------------------------------- layout

fn display(text: impl Into<String>, size: f32, colour: Color) -> impl Bundle {
    styled(text, size, colour, Face::Display, FontWeight(600))
}

/// A strong line of running text.
fn label(text: impl Into<String>, colour: Color) -> impl Bundle {
    styled(text, 17.0, colour, Face::Text, FontWeight(600))
}

fn column(gap: f32) -> Node {
    Node {
        width: Val::Percent(100.0),
        min_width: Val::ZERO,
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        row_gap: Val::Rem(gap),
        ..default()
    }
}

fn row(gap: f32) -> Node {
    Node {
        width: Val::Percent(100.0),
        min_width: Val::ZERO,
        flex_shrink: 0.0,
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Rem(gap),
        row_gap: Val::Rem(gap),
        ..default()
    }
}

pub(super) fn build(root: &mut ChildSpawnerCommands, launcher: &Launcher, logo: impl Bundle) {
    root.spawn((
        Node {
            width: Val::Percent(100.0),
            min_height: Val::Rem(4.0),
            flex_shrink: 0.0,
            flex_wrap: FlexWrap::Wrap,
            padding: UiRect::horizontal(Val::Rem(1.5)),
            ..default()
        },
        Skin::new(Kind::Bar),
        // Stays in place, above the chains, while the plate scrolls.
        IgnoreScroll(BVec2::TRUE),
        ZIndex(5),
    ))
    .with_children(|bar| {
        for page in Page::ALL {
            bar.spawn((
                Button,
                Hovered::default(),
                LauncherControl,
                Pick::Page(*page),
                Skin::new(Kind::Tab),
                Node {
                    min_width: Val::Rem(6.5),
                    height: Val::Rem(4.0),
                    padding: UiRect::new(Val::Rem(1.0), Val::Rem(1.0), Val::ZERO, Val::Rem(0.75)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|tab| {
                tab.spawn(display(page.name(), 25.0, TEXT));
            });
        }
    });
    root.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        padding: UiRect::new(
            Val::Percent(4.0),
            Val::Percent(4.0),
            Val::ZERO,
            Val::Rem(1.5),
        ),
        // Wrapped text reports the height of its narrowest measurement as overflow,
        // which would let the panel scroll far past the plate.
        overflow: Overflow::clip_y(),
        ..default()
    })
    .with_children(|stage| {
        stage
            .spawn((
                Hanging {
                    from: DROP_REM,
                    age: 0.0,
                },
                UiTransform::default(),
                Node {
                    max_width: Val::Percent(100.0),
                    padding: UiRect::top(Val::Rem(2.0)),
                    ..default()
                },
            ))
            .with_children(|hanging| {
                for side in [UiRect::left(Val::Rem(4.0)), UiRect::right(Val::Rem(4.0))] {
                    let left = side.left != Val::ZERO;
                    hanging.spawn((
                        Skin::new(Kind::Chain),
                        Node {
                            position_type: PositionType::Absolute,
                            left: if left { side.left } else { Val::Auto },
                            right: if left { Val::Auto } else { side.right },
                            // Reaches above the bar, so no end shows while the plate swings.
                            top: Val::Rem(-6.0),
                            width: Val::Rem(1.5),
                            height: Val::Rem(8.3),
                            ..default()
                        },
                    ));
                }
                hanging
                    .spawn((
                        Skin::new(Kind::Plate),
                        Node {
                            max_width: Val::Percent(100.0),
                            padding: UiRect::axes(Val::Rem(2.25), Val::Rem(1.9)),
                            ..default()
                        },
                    ))
                    .with_children(|plate| {
                        body(plate, Page::Play, 29.0, |c| play(c, logo));
                        #[cfg(not(target_arch = "wasm32"))]
                        body(plate, Page::Campaign, 42.0, campaign);
                        body(plate, Page::Settings, 42.0, |c| settings(c, launcher));
                        body(plate, Page::Files, 42.0, |c| files(c, launcher));
                    });
            });
    });
}

fn body(
    plate: &mut ChildSpawnerCommands,
    page: Page,
    width: f32,
    fill: impl FnOnce(&mut ChildSpawnerCommands),
) {
    plate
        .spawn((
            PageBody(page),
            Visibility::Hidden,
            Node {
                display: Display::None,
                width: Val::Rem(width),
                max_width: Val::Percent(100.0),
                flex_shrink: 1.0,
                ..column(1.1)
            },
        ))
        .with_children(fill);
}

fn play(c: &mut ChildSpawnerCommands, logo: impl Bundle) {
    c.spawn(logo);
    c.spawn(column(0.1)).with_children(|c| {
        c.spawn((display("", 34.0, TEXT), Readout::Title));
        c.spawn((tint("", 17.0, TEXT_DIM), Readout::Status));
    });
    c.spawn(row(0.6)).with_children(|c| {
        for (addon, name) in [
            (Addon::Roc, "Reign of Chaos"),
            (Addon::Tft, "The Frozen Throne"),
        ] {
            choice(c, Pick::Addon(addon), name, None, 12.0);
        }
    });
    c.spawn(row(1.0)).with_children(|c| {
        for (name, readout) in [
            ("Art", Readout::Art),
            ("Behaviour", Readout::Behaviour),
            ("Resolution scale", Readout::Scale),
        ] {
            c.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_basis: Val::Rem(8.0),
                flex_grow: 1.0,
                ..default()
            })
            .with_children(|c| {
                c.spawn(tint(name, 15.0, TEXT_DIM));
                c.spawn((display("", 22.0, TEXT), readout));
            });
        }
    });
    c.spawn((
        Button,
        Hovered::default(),
        LauncherControl,
        Pick::Menu,
        Skin::new(Kind::Gold),
        Node {
            width: Val::Percent(100.0),
            min_height: Val::Rem(8.0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        },
    ))
    .with_children(|button| {
        button.spawn((
            styled("Play", 80.0, INK, Face::Display, FontWeight(800)),
            // The face reserves far more height than its letters use.
            bevy::text::LineHeight::RelativeToFont(0.95),
        ));
        button.spawn(label("Main menu", INK));
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn campaign(c: &mut ChildSpawnerCommands) {
    c.spawn(display("Choose a chapter", 34.0, TEXT));
    c.spawn((column(0.45), crate::native_campaign::ChapterList));
}

fn settings(c: &mut ChildSpawnerCommands, launcher: &Launcher) {
    c.spawn(display("Game settings", 34.0, TEXT));
    axis(
        c,
        "Build",
        &[(
            Pick::Build(pcx_mpq::Version::V1_29),
            "1.29b",
            "The classic target release.",
        )],
    );
    axis(
        c,
        "Art",
        &[
            (
                Pick::Assets(AssetMode::Vanilla),
                "Vanilla",
                "Classic art exactly as shipped.",
            ),
            (
                Pick::Assets(AssetMode::VanillaReforgedHd),
                "Classic + HD",
                "Classic models, Reforged HD textures where they exist.",
            ),
            (
                Pick::Assets(AssetMode::Reforged),
                "Reforged",
                "Reforged art throughout. Needs CASC staging, unimplemented.",
            ),
        ],
    );
    axis(
        c,
        "Behaviour",
        &[
            (
                Pick::Behaviour(Behaviour::Vanilla),
                "Vanilla",
                "The classic game's behaviour, bugs included. The baseline.",
            ),
            (
                Pick::Behaviour(Behaviour::Reforged),
                "Reforged",
                "Reforged's changed behaviour wholesale. An opt-in difference.",
            ),
            (
                Pick::Behaviour(Behaviour::ReforgedFixes),
                "Fixes",
                "Selective Reforged fixes. No fix is adopted yet, so nothing changes.",
            ),
        ],
    );
    axis(
        c,
        "Resolution scale",
        &[
            (Pick::RenderScale(1), "1×", "Native rendering"),
            (Pick::RenderScale(2), "2×", "4× as many pixels"),
            (Pick::RenderScale(3), "3×", "9× as many pixels"),
            (Pick::RenderScale(4), "4×", "16× as many pixels"),
        ],
    );
    c.spawn((tint(RENDER_SCALE_NOTE, 16.0, TEXT_DIM), RenderStatus));
    c.spawn(row(0.5)).with_children(|c| {
        c.spawn(tint("Selected build", 16.0, TEXT_DIM));
        c.spawn((tint(launcher.mode.id(), 16.0, TEXT), Readout::Mode));
    });
}

fn files(c: &mut ChildSpawnerCommands, launcher: &Launcher) {
    c.spawn(display("Game files", 34.0, TEXT));
    c.spawn(column(0.35)).with_children(|c| {
        c.spawn(label(
            "Installed game directory, ISO or Battle.net folder",
            TEXT,
        ));
        well(c, launcher.source.clone(), Readout::Source);
        c.spawn(row(0.4)).with_children(|c| {
            c.spawn(tint("Detected as", 16.0, TEXT_DIM));
            c.spawn((tint("", 16.0, WARN), Readout::Detected));
        });
    });
    c.spawn(column(0.5)).with_children(|c| {
        c.spawn(label("Selected map", TEXT));
        c.spawn((
            tint("Map source configuration required", 16.0, TEXT_DIM),
            crate::map_source_controls::SelectedMapText,
        ));
        c.spawn(row(0.0)).with_children(|c| {
            c.spawn((
                action_node(),
                Button,
                Hovered::default(),
                LauncherControl,
                crate::map_source_controls::LoadSelectedMap,
                Skin::new(Kind::Stone),
            ))
            .with_children(|button| {
                button.spawn(display("Load selected map data", 20.0, TEXT));
            });
        });
    });
    c.spawn(column(0.5)).with_children(|c| {
        c.spawn(label("Stage", TEXT));
        c.spawn(tint(
            "Prepare and verify your selected game assets. Update checks are not available yet.",
            16.0,
            TEXT_DIM,
        ));
        c.spawn(row(0.6)).with_children(|c| {
            c.spawn((
                action_node(),
                Button,
                Hovered::default(),
                LauncherControl,
                Pick::Stage,
                Skin::new(Kind::Stone),
            ))
            .with_children(|button| {
                button.spawn(display("Stage assets", 20.0, TEXT));
            });
            c.spawn((
                action_node(),
                Button,
                InteractionDisabled,
                LauncherControl,
                Pick::Download,
                Skin::new(Kind::Stone),
            ))
            .with_children(|button| {
                button.spawn(display("No update check", 20.0, DISABLED_FG));
            });
        });
    });
    c.spawn(column(0.35)).with_children(|c| {
        c.spawn(label("Log", TEXT));
        well(c, "Ready.".into(), Readout::Log);
    });
}

/// A recessed field for paths and log lines, in the face that has every glyph they use.
fn well(c: &mut ChildSpawnerCommands, text: String, readout: Readout) {
    c.spawn((
        Skin::new(Kind::Well),
        Node {
            padding: UiRect::axes(Val::Rem(0.9), Val::Rem(0.7)),
            ..column(0.0)
        },
    ))
    .with_children(|c| {
        c.spawn((
            styled(text, 13.0, TEXT, Face::Plain, FontWeight::NORMAL),
            Node {
                width: Val::Percent(100.0),
                min_width: Val::ZERO,
                ..default()
            },
            readout,
        ));
    });
}

fn action_node() -> Node {
    Node {
        flex_basis: Val::Rem(14.0),
        flex_grow: 1.0,
        max_width: Val::Percent(100.0),
        min_height: Val::Rem(3.0),
        padding: UiRect::axes(Val::Rem(1.0), Val::Rem(0.4)),
        justify_content: JustifyContent::Center,
        align_items: AlignItems::Center,
        ..default()
    }
}

fn axis(c: &mut ChildSpawnerCommands, title: &str, options: &[(Pick, &str, &str)]) {
    c.spawn(column(0.35)).with_children(|c| {
        c.spawn(label(title, TEXT));
        c.spawn(row(0.5)).with_children(|c| {
            for (pick, name, what) in options {
                choice(c, *pick, name, Some(what), 7.0);
            }
        });
    });
}

fn choice(c: &mut ChildSpawnerCommands, pick: Pick, name: &str, what: Option<&str>, basis: f32) {
    c.spawn((
        Button,
        Hovered::default(),
        LauncherControl,
        pick,
        Skin::new(Kind::Stone),
        Node {
            flex_basis: Val::Rem(basis),
            flex_grow: 1.0,
            min_width: Val::ZERO,
            max_width: Val::Percent(100.0),
            min_height: Val::Rem(3.25),
            padding: UiRect::axes(Val::Rem(0.9), Val::Rem(0.55)),
            flex_direction: FlexDirection::Column,
            justify_content: if what.is_some() {
                JustifyContent::Start
            } else {
                JustifyContent::Center
            },
            align_items: if what.is_some() {
                AlignItems::Start
            } else {
                AlignItems::Center
            },
            ..default()
        },
    ))
    .with_children(|c| {
        c.spawn(display(name, 22.0, TEXT));
        if let Some(what) = what {
            c.spawn(tint(what, 15.0, TEXT));
        }
    });
}

/// One chapter: its number or title above its name.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn chapter_row(header: &str, name: &str) -> (impl Bundle, impl Bundle, impl Bundle) {
    (
        (
            Button,
            Hovered::default(),
            LauncherControl,
            Skin::new(Kind::Stone),
            Node {
                width: Val::Percent(100.0),
                min_height: Val::Rem(2.75),
                flex_shrink: 0.0,
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                column_gap: Val::Rem(0.75),
                padding: UiRect::axes(Val::Rem(1.0), Val::Rem(0.35)),
                ..default()
            },
        ),
        (
            tint(header, 16.0, TEXT_DIM),
            Node {
                min_width: Val::Rem(8.0),
                ..default()
            },
        ),
        display(name, 20.0, TEXT),
    )
}

/// The heading above the chapters of one campaign.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn campaign_heading(name: &str) -> impl Bundle {
    (
        display(name, 25.0, TEXT),
        Node {
            margin: UiRect::top(Val::Rem(0.6)),
            ..default()
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plate_falls_from_above_and_comes_to_rest() {
        assert_eq!(hang(DROP_REM, 0.0), -DROP_REM);
        assert!(hang(DROP_REM, 0.35) > 0.0, "it dips below its place once");
        // The stop at the end of the swing must not be visible as a jump.
        assert!(hang(DROP_REM, DROP_SECONDS - 0.001).abs() < 0.02);
        assert_eq!(hang(DROP_REM, DROP_SECONDS), 0.0);
    }

    #[test]
    fn a_tab_shows_only_its_page() {
        let mut app = App::new();
        app.insert_resource(Page::Play)
            .add_systems(Update, turn_page);
        for page in Page::ALL {
            app.world_mut()
                .spawn((PageBody(*page), Node::default(), Visibility::Hidden));
        }
        for page in Page::ALL {
            *app.world_mut().resource_mut::<Page>() = *page;
            app.update();
            let world = app.world_mut();
            for (body, node, visibility) in
                world.query::<(&PageBody, &Node, &Visibility)>().iter(world)
            {
                assert_eq!(node.display == Display::Flex, body.0 == *page);
                assert_eq!(*visibility == Visibility::Inherited, body.0 == *page);
            }
        }
    }
}
