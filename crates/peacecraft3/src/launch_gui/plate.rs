//! The launcher's controls: a forged shield on chains, with one page for each tab.
//!
//! Its point is the Play control. Choosing The Frozen Throne freezes it over,
//! and Play hauls it up out of the way before the game starts.

use super::*;
use crate::button_actions::ButtonActions;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;
use bevy::text::FontWeight;
use bevy::ui::{IgnoreScroll, UiTransform, Val2};
use bevy::ui_widgets::{ControlOrientation, Scrollbar, ScrollbarThumb};

/// Seconds for a control to ease into a new state.
const EASE_SECONDS: f32 = 0.14;
/// How far above its place the plate starts, on launch and for a new page.
const DROP_REM: f32 = 34.0;
const PAGE_DROP_REM: f32 = 5.0;
/// After this long the plate's swing is below a pixel and stops.
pub(super) const DROP_SECONDS: f32 = 1.6;
/// How far and how long the chains haul the plate up when Play is pressed.
const HOIST_REM: f32 = 62.0;
const HOIST_SECONDS: f32 = 0.55;
/// Baseline logical pixels per rem for the app outside the launcher.
pub(super) const BASE_REM: f32 = 16.0;
/// Smallest rem that keeps the launcher's text readable in a short window.
const SMALLEST_REM: f32 = 13.0;
/// The Play page needs this many rem of height, and the landscape beside it
/// this many of width.
const FULL_REM: Vec2 = Vec2::new(84.0, 47.0);
/// Every page is this wide, so changing tabs does not resize the plate.
const PAGE_REM: f32 = 33.0;
/// Room around the plate for the snow on top and the icicles below;
/// launcher_forge.wesl measures from the same margins.
const FROST_REM: UiRect = UiRect {
    left: Val::Rem(-0.5),
    right: Val::Rem(-0.5),
    top: Val::Rem(1.0),
    bottom: Val::Rem(-3.5),
};

/// A surface drawn by launcher_forge.wesl; the order is shared with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Plate,
    Bar,
    /// The point of the shield, as the Play control and as plain trim.
    Gold,
    Point,
    Stone,
    Well,
    Tab,
    Chain,
    /// The line beside a heading, and the scrollbar's thumb.
    Rule,
    /// Snow, rime and icicles over the whole plate.
    Frost,
    /// A sliding diamond set into the bar.
    Motion,
    /// One line of a list. Last, since the browser build has no lists.
    #[cfg(not(target_arch = "wasm32"))]
    Row,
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

    fn state(self, mood: f32) -> Vec4 {
        Vec4::new(
            f32::from(u8::from(self.hovered)),
            match self.kind {
                Kind::Gold | Kind::Frost => mood,
                _ => f32::from(u8::from(self.selected)),
            },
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

/// Shown on one page, or on every page but it.
#[derive(Component, Clone, Copy)]
pub(super) enum PageBody {
    On(Page),
    Off(Page),
}

impl PageBody {
    fn shown(self, page: Page) -> bool {
        match self {
            Self::On(own) => own == page,
            Self::Off(other) => other != page,
        }
    }
}

#[derive(Component)]
pub(super) struct TabBar;

/// How the plate hangs, and the seconds since it started to.
#[derive(Component, Debug, PartialEq)]
pub(super) enum Hanging {
    Falling {
        from: f32,
        age: f32,
    },
    /// On its way up; `play` is the control to act on once it is gone.
    Rising {
        play: Entity,
        age: f32,
    },
}

/// Whether all launcher plate surface easing has settled.
#[derive(Resource, Default)]
pub(super) struct PlateSettled(pub(super) bool);

pub(super) fn install(app: &mut App) {
    bevy::asset::embedded_asset!(app, "launcher_forge.wesl");
    app.add_plugins(UiMaterialPlugin::<ForgeMaterial>::default())
        .init_resource::<Page>()
        .init_resource::<PlateSettled>()
        .add_systems(
            Update,
            (
                (tab_keys, hoist)
                    .chain()
                    .run_if(super::launcher_is_shown)
                    .before(LauncherInput),
                (
                    fit,
                    (
                        turn_page,
                        swing,
                        dress.after(ambience::animate),
                        show_scrollbar,
                    )
                        .chain()
                        .run_if(super::launcher_is_shown),
                )
                    .chain()
                    .after(super::show_menu_or_launcher),
            ),
        );
}

/// Arrow keys follow the visual order of the page tabs, including the shorter
/// browser list. Leave Tab and Shift+Tab to Bevy's ordinary focus navigation.
fn tab_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
    mut visible: ResMut<bevy::input_focus::InputFocusVisible>,
    picks: Query<(Entity, &Pick), Without<InteractionDisabled>>,
    hanging: Query<&Hanging>,
    mut commands: Commands,
) {
    let left = keys.just_pressed(KeyCode::ArrowLeft);
    let right = keys.just_pressed(KeyCode::ArrowRight);
    if left == right
        || keys.any_pressed([
            KeyCode::AltLeft,
            KeyCode::AltRight,
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ])
    {
        return;
    }
    let Some((_, Pick::Page(current))) = focus.get().and_then(|e| picks.get(e).ok()) else {
        return;
    };
    if hanging
        .iter()
        .any(|plate| matches!(plate, Hanging::Rising { .. }))
    {
        return;
    }
    let Some(index) = Page::ALL.iter().position(|p| p == current) else {
        return;
    };
    let count = Page::ALL.len();
    let next = (index + if left { count - 1 } else { 1 }) % count;
    let target = Pick::Page(Page::ALL[next]);
    if let Some((entity, _)) = picks.iter().find(|(_, pick)| **pick == target) {
        focus.set(entity, bevy::input_focus::FocusCause::Navigated);
        visible.0 = true;
        commands.trigger(bevy::ui_widgets::Activate { entity });
    }
}

/// Pixels in one rem for a window of this logical size, so the whole Play page
/// stays in view and the plate keeps its share of a large screen.
fn plate_rem(width: f32, height: f32) -> f32 {
    (width / FULL_REM.x)
        .max(BASE_REM)
        .min(height / FULL_REM.y)
        .round()
        .clamp(SMALLEST_REM, BASE_REM * 3.0)
}

fn fit(
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    panels: Query<&Visibility, With<LauncherPanel>>,
    mut rem: ResMut<bevy::text::RemSize>,
) {
    // RemSize is shared. Restore it before layout on the very frame that
    // hands the screen to the intro, original menu or campaign.
    let size = if super::launcher_is_shown(panels)
        && let Ok(window) = windows.single()
    {
        plate_rem(window.width(), window.height())
    } else {
        BASE_REM
    };
    rem.set_if_neq(bevy::text::RemSize(size));
}

/// Vertical offset, in rem, of a plate that fell `from` rem and swings to rest.
fn hang(from: f32, age: f32) -> f32 {
    if age >= DROP_SECONDS {
        return 0.0;
    }
    -from * (-5.2 * age).exp() * (6.5 * age).cos()
}

/// Vertical offset, in rem, of a plate being hauled up: the chains give once,
/// then take it away.
fn lift(age: f32) -> f32 {
    let t = (age / HOIST_SECONDS).clamp(0.0, 1.0);
    0.9 * (std::f32::consts::TAU * t).sin() * (1.0 - t) - HOIST_REM * t * t * t
}

/// Holds a press of Play back until the plate has left the screen.
fn hoist(
    time: Res<Time<Real>>,
    motion: Res<ambience::Motion>,
    picks: Query<&Pick>,
    mut plates: Query<&mut Hanging>,
    mut actions: ResMut<ButtonActions>,
) {
    let Ok(mut hanging) = plates.single_mut() else {
        return;
    };
    match &mut *hanging {
        Hanging::Falling { .. } => {
            let play = actions
                .entities
                .iter()
                .copied()
                .find(|entity| picks.get(*entity).is_ok_and(|pick| *pick == Pick::Menu));
            if motion.0
                && let Some(play) = play
            {
                actions.entities.clear();
                *hanging = Hanging::Rising { play, age: 0.0 };
            }
        }
        Hanging::Rising { play, age } => {
            *age += time.delta_secs().min(0.05);
            actions.entities.clear();
            if *age >= HOIST_SECONDS {
                actions.entities.push(*play);
                // Ready to fall back in if the launcher stays or returns.
                *hanging = Hanging::Falling {
                    from: DROP_REM,
                    age: 0.0,
                };
            }
        }
    }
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
        let shown = body.shown(*page);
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
        *hanging = Hanging::Falling {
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
        let offset = match *hanging {
            Hanging::Falling { age, .. } if age >= DROP_SECONDS => 0.0,
            Hanging::Falling { from, age } => {
                // Turning motion back on must not replay a suspended drop.
                let age = if motion.0 {
                    age + time.delta_secs().min(0.05)
                } else {
                    DROP_SECONDS
                };
                *hanging = Hanging::Falling { from, age };
                hang(from, age)
            }
            Hanging::Rising { age, .. } => lift(age),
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
    Option<&'static mut UiTransform>,
);

/// Shows the scroll position only while a page is longer than the window.
fn show_scrollbar(
    panels: Query<&ComputedNode, With<LauncherPanel>>,
    headers: Query<&ComputedNode, With<TabBar>>,
    rem: Res<bevy::text::RemSize>,
    mut bars: Query<(&Scrollbar, &mut Visibility, &mut Node)>,
) {
    let Ok(header) = headers.single() else {
        return;
    };
    let top = Val::Px(header.size().y * header.inverse_scale_factor() + 0.6 * rem.0);
    for (bar, mut visibility, mut node) in &mut bars {
        if let Ok(panel) = panels.get(bar.target) {
            // A narrow window can wrap the tabs onto more than one line.
            if node.top != top {
                node.top = top;
            }
            visibility.set_if_neq(if panel.content_size().y > panel.size().y + 1.0 {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
    }
}

type ChangedSkinFilter = Or<(Changed<Skin>, Changed<ComputedNode>, Added<Skin>)>;

fn dress(
    mut commands: Commands,
    mut settled: ResMut<PlateSettled>,
    time: Res<Time<Real>>,
    look: (
        Res<ambience::Motion>,
        Res<ambience::Mood>,
        Res<bevy::text::RemSize>,
    ),
    mut skins: Query<DressData>,
    changed_skins: Query<(), ChangedSkinFilter>,
    mut materials: ResMut<Assets<ForgeMaterial>>,
) {
    let (motion, mood, rem) = look;
    if settled.0
        && !motion.is_changed()
        && !mood.is_changed()
        && !rem.is_changed()
        && changed_skins.is_empty()
    {
        return;
    }
    let mut all_settled = true;
    for (entity, skin, node, material, transform) in &mut skins {
        let scale = node.inverse_scale_factor();
        if scale <= 0.0 {
            all_settled = false;
            continue;
        }
        let surface = Vec4::new(
            f32::from(skin.kind as u8),
            rem.0 / scale,
            f32::from(u8::from(motion.0)),
            f32::from(u8::from(skin.disabled)),
        );
        let target = skin.state(mood.0);
        let Some(material) = material else {
            commands
                .entity(entity)
                .insert(MaterialNode(materials.add(ForgeMaterial {
                    surface,
                    state: target,
                })));
            all_settled = false;
            continue;
        };
        let Some(current) = materials.get(&material.0) else {
            all_settled = false;
            continue;
        };
        let limit = Vec4::splat(if motion.0 {
            time.delta_secs() / EASE_SECONDS
        } else {
            1.0
        });
        let state = current.state + (target - current.state).clamp(-limit, limit);
        if state != target {
            all_settled = false;
        }
        // Play is a moving part: it slides up into the plate while held.
        if skin.kind == Kind::Gold
            && let Some(mut transform) = transform
        {
            transform.set_if_neq(UiTransform::from_translation(Val2::new(
                Val::ZERO,
                Val::Rem(-0.22 * state.z),
            )));
        }
        // Writing a material uploads it again, so leave settled ones alone.
        if (current.surface, current.state) != (surface, state)
            && let Some(mut material) = materials.get_mut(&material.0)
        {
            material.surface = surface;
            material.state = state;
        }
    }
    if settled.0 != all_settled {
        settled.0 = all_settled;
    }
}

// ------------------------------------------------------------------- layout

fn display(text: impl Into<String>, size: f32, colour: Color) -> impl Bundle {
    styled(text, size, colour, Face::Display, FontWeight(600))
}

/// The name of a control.
fn name(text: impl Into<String>, size: f32, colour: Color) -> impl Bundle {
    styled(text, size, colour, Face::Text, FontWeight(600))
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
            padding: UiRect::horizontal(Val::Rem(1.0)),
            ..default()
        },
        Skin::new(Kind::Bar),
        TabBar,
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
                    min_width: Val::Rem(5.75),
                    height: Val::Rem(4.0),
                    padding: UiRect::new(Val::Rem(0.75), Val::Rem(0.75), Val::ZERO, Val::Rem(0.75)),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    ..default()
                },
            ))
            .with_children(|tab| {
                tab.spawn(name(page.name(), 22.0, TEXT));
            });
        }
        // Keep the switch on the bar so a player can stop motion immediately,
        // without first setting the shield swinging by changing tabs.
        bar.spawn((
            Button,
            Hovered::default(),
            LauncherControl,
            Pick::Motion,
            Skin::new(Kind::Motion),
            Node {
                width: Val::Rem(9.25),
                height: Val::Rem(4.0),
                margin: UiRect::left(Val::Auto),
                padding: UiRect::new(Val::Rem(3.8), Val::Rem(0.25), Val::ZERO, Val::Rem(0.5)),
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|toggle| {
            toggle.spawn((name("", 18.0, TEXT), Readout::Motion));
        });
    });
    let panel = root.target_entity();
    root.spawn((
        Scrollbar::new(panel, ControlOrientation::Vertical, 48.0),
        IgnoreScroll(BVec2::TRUE),
        Skin::new(Kind::Well),
        Visibility::Hidden,
        ZIndex(4),
        Node {
            position_type: PositionType::Absolute,
            right: Val::Rem(0.4),
            top: Val::Rem(4.6),
            bottom: Val::Rem(0.6),
            width: Val::Rem(0.75),
            ..default()
        },
    ))
    .with_children(|bar| {
        bar.spawn((ScrollbarThumb::default(), Skin::new(Kind::Rule)));
    });
    root.spawn(Node {
        width: Val::Percent(100.0),
        flex_shrink: 0.0,
        padding: UiRect::new(
            Val::Percent(4.0),
            Val::Percent(4.0),
            Val::ZERO,
            Val::Rem(4.0),
        ),
        // Wrapped text reports the height of its narrowest measurement as overflow,
        // which would let the panel scroll far past the plate.
        overflow: Overflow::clip_y(),
        ..default()
    })
    .with_children(|stage| {
        stage
            .spawn((
                Hanging::Falling {
                    from: DROP_REM,
                    age: 0.0,
                },
                UiTransform::default(),
                Node {
                    max_width: Val::Percent(100.0),
                    flex_direction: FlexDirection::Column,
                    padding: UiRect::top(Val::Rem(2.0)),
                    ..default()
                },
            ))
            .with_children(|hanging| {
                hanging.spawn((
                    Node {
                        position_type: PositionType::Absolute,
                        left: Val::Rem(0.5),
                        right: Val::Rem(0.5),
                        top: Val::Rem(3.0),
                        bottom: Val::Rem(2.0),
                        ..default()
                    },
                    BoxShadow::new(
                        Color::BLACK.with_alpha(0.8),
                        Val::ZERO,
                        Val::Rem(1.0),
                        Val::Rem(0.2),
                        Val::Rem(2.0),
                    ),
                ));
                for left in [true, false] {
                    let edge = |on: bool| if on { Val::Rem(4.0) } else { Val::Auto };
                    hanging.spawn((
                        Skin::new(Kind::Chain),
                        Node {
                            position_type: PositionType::Absolute,
                            left: edge(left),
                            right: edge(!left),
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
                            padding: UiRect::new(
                                Val::Rem(2.25),
                                Val::Rem(2.25),
                                Val::Rem(1.9),
                                Val::Rem(1.6),
                            ),
                            ..default()
                        },
                    ))
                    .with_children(|plate| {
                        body(plate, Page::Play, |c| play(c, logo));
                        #[cfg(not(target_arch = "wasm32"))]
                        body(plate, Page::Campaign, campaign);
                        body(plate, Page::Settings, |c| settings(c, launcher));
                        body(plate, Page::Files, |c| files(c, launcher));
                    });
                point(hanging);
                hanging.spawn((
                    Skin::new(Kind::Frost),
                    Pickable::IGNORE,
                    ZIndex(2),
                    Node {
                        position_type: PositionType::Absolute,
                        left: FROST_REM.left,
                        right: FROST_REM.right,
                        top: FROST_REM.top,
                        bottom: FROST_REM.bottom,
                        ..default()
                    },
                ));
            });
    });
}

/// The point of the shield: the Play control on its page, plain trim on the others.
fn point(hanging: &mut ChildSpawnerCommands) {
    hanging
        .spawn((
            Button,
            Hovered::default(),
            LauncherControl,
            Pick::Menu,
            PageBody::On(Page::Play),
            Visibility::Hidden,
            Skin::new(Kind::Gold),
            UiTransform::default(),
            Node {
                display: Display::None,
                width: Val::Percent(100.0),
                height: Val::Rem(10.0),
                flex_shrink: 0.0,
                // Centres the word above the point rather than in the rectangle.
                padding: UiRect::bottom(Val::Rem(2.0)),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_children(|button| {
            button.spawn((
                styled("Play", 84.0, INK, Face::Display, FontWeight(800)),
                // The face reserves far more height than its letters use.
                bevy::text::LineHeight::RelativeToFont(0.95),
                // The lit lower lip of letters struck into the metal.
                TextShadow {
                    offset: Vec2::new(0.0, 1.5),
                    color: Color::srgba(1.0, 0.9, 0.62, 0.6),
                },
            ));
            button.spawn(label("Main menu", INK));
        });
    hanging.spawn((
        PageBody::Off(Page::Play),
        Visibility::Hidden,
        Skin::new(Kind::Point),
        Node {
            display: Display::None,
            width: Val::Percent(100.0),
            height: Val::Rem(3.6),
            flex_shrink: 0.0,
            ..default()
        },
    ));
}

fn body(
    plate: &mut ChildSpawnerCommands,
    page: Page,
    fill: impl FnOnce(&mut ChildSpawnerCommands),
) {
    plate
        .spawn((
            PageBody::On(page),
            Visibility::Hidden,
            Node {
                display: Display::None,
                width: Val::Rem(PAGE_REM),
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
        for (addon, title) in [
            (Addon::Roc, "Reign of Chaos"),
            (Addon::Tft, "The Frozen Throne"),
        ] {
            choice(c, Pick::Addon(addon), title, None, 12.0);
        }
    });
    c.spawn(row(1.0)).with_children(|c| {
        for (what, readout) in [
            ("Art", Readout::Art),
            ("Rules", Readout::Behaviour),
            ("Resolution", Readout::Scale),
        ] {
            c.spawn(Node {
                flex_direction: FlexDirection::Column,
                flex_basis: Val::Rem(8.0),
                flex_grow: 1.0,
                ..default()
            })
            .with_children(|c| {
                c.spawn(tint(what, 16.0, TEXT_DIM));
                c.spawn((name("", 22.0, TEXT), readout));
            });
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn campaign(c: &mut ChildSpawnerCommands) {
    c.spawn(display("Choose a chapter", 34.0, TEXT));
    c.spawn((column(0.0), crate::native_campaign::ChapterList));
}

fn settings(c: &mut ChildSpawnerCommands, launcher: &Launcher) {
    c.spawn(Node {
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        ..row(0.5)
    })
    .with_children(|c| {
        c.spawn(display("Game settings", 34.0, TEXT));
        c.spawn(label(format!("Build {}", launcher.mode.build), TEXT_DIM));
    });
    axis(
        c,
        "Art",
        &[
            (
                Pick::Assets(AssetMode::Vanilla),
                "Vanilla",
                "Original models and textures.",
            ),
            (
                Pick::Assets(AssetMode::VanillaReforgedHd),
                "Classic + HD",
                "Classic models with HD textures where available.",
            ),
            (
                Pick::Assets(AssetMode::Reforged),
                "Reforged",
                "Not supported yet. Play needs one of the others.",
            ),
        ],
    );
    axis(
        c,
        "Rules",
        &[
            (
                Pick::Behaviour(Behaviour::Vanilla),
                "Vanilla",
                "Classic rules, bugs included.",
            ),
            (
                Pick::Behaviour(Behaviour::Reforged),
                "Reforged",
                "Use Reforged behaviour throughout.",
            ),
            (
                Pick::Behaviour(Behaviour::ReforgedFixes),
                "Fixes",
                "Same as Vanilla until fixes are added.",
            ),
        ],
    );
    c.spawn(column(0.35)).with_children(|c| {
        c.spawn(label("Resolution", TEXT));
        c.spawn(row(0.5)).with_children(|c| {
            // Wrap in pairs before falling back to a single column.
            for pair in [[1, 2], [3, 4]] {
                c.spawn(Node {
                    flex_basis: Val::Rem(18.0),
                    flex_grow: 1.0,
                    max_width: Val::Percent(100.0),
                    ..row(0.5)
                })
                .with_children(|c| {
                    for factor in pair {
                        let detail = if factor == 1 {
                            "Native".to_owned()
                        } else {
                            format!("{}× the pixels", factor * factor)
                        };
                        choice(
                            c,
                            Pick::RenderScale(factor),
                            &format!("{factor}×"),
                            Some(&detail),
                            7.0,
                        );
                    }
                });
            }
        });
        c.spawn((tint(RENDER_SCALE_NOTE, 16.0, TEXT_DIM), RenderStatus));
    });
    c.spawn(row(0.5)).with_children(|c| {
        c.spawn(tint("Configuration", 16.0, TEXT_DIM));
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
        #[cfg(not(target_arch = "wasm32"))]
        c.spawn(tint(
            "Set PEACECRAFT3_INSTALL before starting to use another one.",
            16.0,
            TEXT_DIM,
        ));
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
                button.spawn(name("Load selected map data", 20.0, TEXT));
            });
        });
    });
    c.spawn(column(0.5)).with_children(|c| {
        c.spawn(label("Stage", TEXT));
        c.spawn(tint(
            "Prepare and verify your selected game assets.",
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
                button.spawn(name("Stage assets", 20.0, TEXT));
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
            for (pick, title, what) in options {
                choice(c, *pick, title, Some(what), 10.0);
            }
        });
    });
}

fn choice(c: &mut ChildSpawnerCommands, pick: Pick, title: &str, what: Option<&str>, basis: f32) {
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
        c.spawn(name(title, 22.0, TEXT));
        if let Some(what) = what {
            c.spawn(tint(what, 16.0, TEXT));
        }
    });
}

/// One chapter: its number or title above its name.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn chapter_row(header: &str, title: &str) -> (impl Bundle, impl Bundle, impl Bundle) {
    (
        (
            Button,
            Hovered::default(),
            LauncherControl,
            Skin::new(Kind::Row),
            Node {
                width: Val::Percent(100.0),
                min_height: Val::Rem(2.75),
                flex_shrink: 0.0,
                flex_wrap: FlexWrap::Wrap,
                align_items: AlignItems::Center,
                column_gap: Val::Rem(0.75),
                padding: UiRect::new(Val::Rem(1.6), Val::Rem(1.0), Val::Rem(0.35), Val::Rem(0.35)),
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
        name(title, 20.0, TEXT),
    )
}

/// The heading above the chapters of one campaign.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn campaign_heading(title: &str) -> impl Bundle {
    (
        Node {
            align_items: AlignItems::Center,
            margin: UiRect::top(Val::Rem(0.8)),
            ..row(0.9)
        },
        children![
            display(title, 26.0, TEXT),
            (
                Skin::new(Kind::Rule),
                Node {
                    flex_grow: 1.0,
                    flex_basis: Val::Rem(4.0),
                    height: Val::Rem(0.8),
                    ..default()
                },
            ),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plate_scales_with_both_logical_window_dimensions() {
        assert_eq!(plate_rem(640.0, 800.0), BASE_REM);
        assert_eq!(plate_rem(880.0, 860.0), BASE_REM);
        assert_eq!(plate_rem(1280.0, 1600.0), BASE_REM);
        assert_eq!(plate_rem(1920.0, 1080.0), 23.0);
        assert_eq!(plate_rem(3840.0, 2160.0), 46.0);
        // A short window shrinks the launcher instead of cutting off Play.
        assert_eq!(plate_rem(1152.0, 648.0), 14.0);
        assert_eq!(plate_rem(1920.0, 300.0), SMALLEST_REM);
    }

    #[test]
    fn the_launcher_restores_the_root_size_when_hidden() {
        use bevy::text::RemSize;
        use bevy::window::{PrimaryWindow, WindowResolution};

        let mut app = App::new();
        app.insert_resource(RemSize(BASE_REM))
            .add_systems(Update, fit);
        app.world_mut().spawn((
            PrimaryWindow,
            Window {
                resolution: WindowResolution::new(3840, 2160).with_scale_factor_override(2.0),
                ..default()
            },
        ));
        let panel = app
            .world_mut()
            .spawn((LauncherPanel, Visibility::Visible))
            .id();
        app.update();
        assert_eq!(app.world().resource::<RemSize>().0, 23.0);
        app.world_mut().entity_mut(panel).insert(Visibility::Hidden);
        app.update();
        assert_eq!(app.world().resource::<RemSize>().0, BASE_REM);
    }

    #[test]
    fn the_plate_falls_from_above_and_comes_to_rest() {
        assert_eq!(hang(DROP_REM, 0.0), -DROP_REM);
        assert!(hang(DROP_REM, 0.35) > 0.0, "it dips below its place once");
        // The stop at the end of the swing must not be visible as a jump.
        assert!(hang(DROP_REM, DROP_SECONDS - 0.001).abs() < 0.02);
        assert_eq!(hang(DROP_REM, DROP_SECONDS), 0.0);
    }

    #[test]
    fn restoring_motion_does_not_replay_a_drop() {
        let mut app = App::new();
        app.insert_resource(ambience::Motion(true))
            .insert_resource(Time::<Real>::default())
            .add_systems(Update, swing);
        let shield = app
            .world_mut()
            .spawn((
                Hanging::Falling {
                    from: PAGE_DROP_REM,
                    age: 0.0,
                },
                UiTransform::default(),
            ))
            .id();
        app.update();
        assert_ne!(
            app.world()
                .get::<UiTransform>(shield)
                .unwrap()
                .translation
                .y,
            Val::ZERO
        );
        for enabled in [false, true] {
            app.world_mut().resource_mut::<ambience::Motion>().0 = enabled;
            app.update();
            assert_eq!(
                app.world()
                    .get::<UiTransform>(shield)
                    .unwrap()
                    .translation
                    .y,
                Val::Rem(0.0)
            );
        }
    }

    #[test]
    fn play_starts_the_game_once_after_the_plate_has_left() {
        let mut app = App::new();
        app.insert_resource(ambience::Motion(true))
            .insert_resource(Time::<Real>::default())
            .init_resource::<ButtonActions>()
            .add_systems(Update, hoist);
        let play = app.world_mut().spawn(Pick::Menu).id();
        let plate = app
            .world_mut()
            .spawn(Hanging::Falling {
                from: DROP_REM,
                age: DROP_SECONDS,
            })
            .id();
        let mut started = 0;
        let frames = (HOIST_SECONDS / 0.05).ceil() as usize + 4;
        for frame in 0..frames {
            // An impatient second press while it rises must not count.
            if frame < 4 {
                app.world_mut().resource_mut::<ButtonActions>().entities = vec![play];
            }
            app.world_mut()
                .resource_mut::<Time<Real>>()
                .advance_by(std::time::Duration::from_millis(50));
            app.update();
            let mut actions = app.world_mut().resource_mut::<ButtonActions>();
            let passed = std::mem::take(&mut actions.entities);
            if !passed.is_empty() {
                assert_eq!(passed, [play]);
                started += 1;
                // Whatever keeps the launcher on screen gets its plate back.
                assert_eq!(
                    app.world().get::<Hanging>(plate),
                    Some(&Hanging::Falling {
                        from: DROP_REM,
                        age: 0.0
                    })
                );
            }
        }
        assert_eq!(started, 1);
        assert_eq!(lift(0.0), 0.0);
        assert!(lift(HOIST_SECONDS * 0.15) > 0.0, "the chains give first");
        assert!(lift(HOIST_SECONDS) <= -FULL_REM.y, "it clears the window");
    }

    #[test]
    fn reduced_motion_starts_the_game_at_once() {
        let mut app = App::new();
        app.insert_resource(ambience::Motion(false))
            .insert_resource(Time::<Real>::default())
            .init_resource::<ButtonActions>()
            .add_systems(Update, hoist);
        let play = app.world_mut().spawn(Pick::Menu).id();
        app.world_mut().spawn(Hanging::Falling {
            from: DROP_REM,
            age: 0.0,
        });
        app.world_mut().resource_mut::<ButtonActions>().entities = vec![play];
        app.update();
        assert_eq!(app.world().resource::<ButtonActions>().entities, [play]);
    }

    #[test]
    fn arrows_wrap_the_tabs_and_leave_other_controls_alone() {
        use bevy::input_focus::{FocusCause, InputFocus, InputFocusVisible};

        let mut app = App::new();
        crate::button_actions::install(&mut app);
        app.init_resource::<InputFocus>()
            .init_resource::<InputFocusVisible>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, tab_keys);
        let play = app.world_mut().spawn((Button, Pick::Page(Page::Play))).id();
        let files = app
            .world_mut()
            .spawn((Button, Pick::Page(Page::Files)))
            .id();
        let motion = app.world_mut().spawn((Button, Pick::Motion)).id();
        for (start, key, target) in [
            (play, KeyCode::ArrowLeft, Some(files)),
            (files, KeyCode::ArrowRight, Some(play)),
            (motion, KeyCode::ArrowLeft, None),
        ] {
            let world = app.world_mut();
            world
                .resource_mut::<InputFocus>()
                .set(start, FocusCause::Auto);
            world.resource_mut::<InputFocusVisible>().0 = false;
            world.resource_mut::<ButtonActions>().entities.clear();
            let mut keys = ButtonInput::default();
            keys.press(key);
            world.insert_resource(keys);
            app.update();
            let world = app.world();
            assert_eq!(
                world.resource::<InputFocus>().get(),
                Some(target.unwrap_or(start))
            );
            assert_eq!(world.resource::<InputFocusVisible>().0, target.is_some());
            assert_eq!(
                world.resource::<ButtonActions>().entities,
                target.as_slice()
            );
        }
    }

    #[test]
    fn a_tab_shows_only_its_page() {
        let mut app = App::new();
        app.insert_resource(Page::Play)
            .add_systems(Update, turn_page);
        for page in Page::ALL {
            app.world_mut()
                .spawn((PageBody::On(*page), Node::default(), Visibility::Hidden));
        }
        app.world_mut().spawn((
            PageBody::Off(Page::Play),
            Node::default(),
            Visibility::Hidden,
        ));
        for page in Page::ALL {
            *app.world_mut().resource_mut::<Page>() = *page;
            app.update();
            let world = app.world_mut();
            for (body, node, visibility) in
                world.query::<(&PageBody, &Node, &Visibility)>().iter(world)
            {
                let shown = match body {
                    PageBody::On(own) => own == page,
                    PageBody::Off(_) => *page != Page::Play,
                };
                assert_eq!(node.display == Display::Flex, shown);
                assert_eq!(*visibility == Visibility::Inherited, shown);
            }
        }
    }
}
