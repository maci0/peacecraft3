//! The launcher's animated backdrop and logo.
//!
//! Everything here is project artwork and procedural light. The edition only
//! picks a mood; no colour or effect claims to come from the original game.

use super::{Launcher, LauncherPanel};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

/// Seconds for the backdrop to rise from black.
const ENTRANCE_SECONDS: f32 = 1.8;
/// Seconds to cross between the two edition moods.
const MOOD_SECONDS: f32 = 1.4;
/// A long first frame must not skip the entrance.
const MAX_STEP_SECONDS: f32 = 0.05;

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct SkyMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub(super) landscape: Handle<Image>,
    /// Edition mood, scroll shade, entrance and motion, as launcher_sky.wesl reads them.
    #[uniform(2)]
    pub(super) settings: Vec4,
    /// Where the pointer is, from -1 to 1 across the window.
    #[uniform(3)]
    pub(super) look: Vec4,
}

impl UiMaterial for SkyMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://peacecraft3/launch_gui/launcher_sky.wesl".into()
    }
}

#[derive(Asset, TypePath, AsBindGroup, Debug, Clone)]
pub(super) struct LogoMaterial {
    #[texture(0)]
    #[sampler(1)]
    pub(super) logo: Handle<Image>,
    /// Motion and entrance, as launcher_logo.wesl reads them.
    #[uniform(2)]
    pub(super) settings: Vec4,
}

impl UiMaterial for LogoMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://peacecraft3/launch_gui/launcher_logo.wesl".into()
    }
}

/// Session preference for launcher motion. Browsers supply the initial value.
#[derive(Resource)]
pub(super) struct Motion(pub(super) bool);

/// The edition mood on screen, from 0, ember, to 1, frozen. The plate freezes with it.
#[derive(Resource, Default, PartialEq)]
pub(super) struct Mood(pub(super) f32);

/// Whether the sky/logo entrance & mood transitions have settled.
#[derive(Resource, Default)]
pub(super) struct AmbienceSettled(pub(super) bool);

/// Whether cursor parallax easing has settled.
#[derive(Resource, Default)]
pub(super) struct LookSettled(pub(super) bool);

pub(super) fn install(app: &mut App) {
    bevy::asset::embedded_asset!(app, "launcher_sky.wesl");
    bevy::asset::embedded_asset!(app, "launcher_logo.wesl");
    app.add_plugins((
        UiMaterialPlugin::<SkyMaterial>::default(),
        UiMaterialPlugin::<LogoMaterial>::default(),
    ))
    .insert_resource(Motion(!prefers_reduced_motion()))
    .init_resource::<Mood>()
    .init_resource::<AmbienceSettled>()
    .init_resource::<LookSettled>()
    .add_systems(Startup, spawn_sky)
    .add_systems(
        Update,
        (animate, look_around)
            .chain()
            .after(super::show_menu_or_launcher),
    );
}

#[cfg(target_arch = "wasm32")]
fn prefers_reduced_motion() -> bool {
    web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|query| query.matches())
}

#[cfg(not(target_arch = "wasm32"))]
fn prefers_reduced_motion() -> bool {
    false
}

fn decode(png: &[u8]) -> Result<Image, bevy::image::TextureError> {
    Image::from_buffer(
        png,
        bevy::image::ImageType::Extension("png"),
        bevy::image::CompressedImageFormats::NONE,
        true,
        bevy::image::ImageSampler::linear(),
        bevy::asset::RenderAssetUsages::default(),
    )
}

pub(super) fn landscape() -> Result<Image, bevy::image::TextureError> {
    decode(include_bytes!("../../art/launcher-landscape.png"))
}

pub(super) fn logo() -> Result<Image, bevy::image::TextureError> {
    decode(include_bytes!("../../art/launcher-logo.png"))
}

/// The logo node, sized from the decoded image so it never stretches.
pub(super) fn logo_node(
    images: &mut Assets<Image>,
    materials: &mut Assets<LogoMaterial>,
) -> impl Bundle {
    let logo = logo().expect("bundled launcher logo must decode");
    let aspect = logo.size().as_vec2();
    (
        Node {
            width: Val::Percent(100.0),
            aspect_ratio: Some(aspect.x / aspect.y),
            flex_shrink: 0.0,
            ..default()
        },
        MaterialNode(materials.add(LogoMaterial {
            logo: images.add(logo),
            settings: Vec4::ZERO,
        })),
        Name::new("PeaceCraft III"),
        Pickable::IGNORE,
    )
}

fn spawn_sky(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<SkyMaterial>>,
) {
    let landscape = landscape().expect("bundled launcher artwork must decode");
    commands.spawn((
        Name::new("Launcher sky"),
        Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        },
        // A separate root, so scrolling the settings does not move it.
        GlobalZIndex(-1),
        Pickable::IGNORE,
        MaterialNode(materials.add(SkyMaterial {
            landscape: images.add(landscape),
            settings: Vec4::ZERO,
            look: Vec4::ZERO,
        })),
    ));
}

/// Leans the view a little towards the pointer.
fn look_around(
    time: Res<Time<Real>>,
    motion: Res<Motion>,
    mut settled: ResMut<LookSettled>,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
    skies: Query<(&MaterialNode<SkyMaterial>, &Visibility)>,
    mut materials: ResMut<Assets<SkyMaterial>>,
) {
    if !motion.0 {
        if !settled.0 {
            settled.0 = true;
        }
        return;
    }
    // Outside the window the view stays where it was.
    let Some(target) = windows
        .single()
        .ok()
        .and_then(|window| Some(window.cursor_position()? / window.size() * 2.0 - 1.0))
    else {
        if !settled.0 {
            settled.0 = true;
        }
        return;
    };
    let mut moving = false;
    for (sky, visibility) in &skies {
        if *visibility == Visibility::Hidden {
            continue;
        }
        let Some(current) = materials.get(&sky.0).map(|m| m.look.xy()) else {
            continue;
        };
        let ease = 1.0 - (-time.delta_secs() * 3.0).exp();
        let next = current.lerp(target.clamp(Vec2::NEG_ONE, Vec2::ONE), ease);
        // Writing a material uploads it again, so stop once the move is invisible.
        if next.distance(target) > 0.002 {
            moving = true;
            if let Some(mut material) = materials.get_mut(&sky.0) {
                material.look = next.extend(0.0).extend(0.0);
            }
        }
    }
    if settled.0 == moving {
        settled.0 = !moving;
    }
}

/// The next backdrop settings after `step` seconds.
fn advance(current: Vec4, expansion: bool, shade: f32, motion: bool, step: f32) -> Vec4 {
    let mood = if expansion { 1.0 } else { 0.0 };
    // Start in the selected mood, and jump there when motion is unwanted.
    let frost = if !motion || current.z == 0.0 {
        mood
    } else {
        let limit = step / MOOD_SECONDS;
        current.x + (mood - current.x).clamp(-limit, limit)
    };
    let entrance = if motion {
        (current.z + step / ENTRANCE_SECONDS).min(1.0)
    } else {
        1.0
    };
    Vec4::new(
        frost,
        shade.clamp(0.0, 1.0),
        entrance,
        f32::from(u8::from(motion)),
    )
}

pub(super) type PanelData = (
    &'static Visibility,
    &'static ScrollPosition,
    &'static ComputedNode,
);

pub(super) fn animate(
    time: Res<Time<Real>>,
    launcher: Res<Launcher>,
    (motion, mut mood, mut settled): (Res<Motion>, ResMut<Mood>, ResMut<AmbienceSettled>),
    panels: Query<PanelData, (With<LauncherPanel>, Without<MaterialNode<SkyMaterial>>)>,
    mut skies: Query<(&MaterialNode<SkyMaterial>, &mut Visibility)>,
    logos: Query<&MaterialNode<LogoMaterial>>,
    materials: (ResMut<Assets<SkyMaterial>>, ResMut<Assets<LogoMaterial>>),
) {
    let (mut sky_materials, mut logo_materials) = materials;
    let Ok((shown, scroll, panel)) = panels.single() else {
        if settled.0 {
            settled.0 = false;
        }
        return;
    };
    let mut all_settled = !skies.is_empty() && *shown == Visibility::Visible;
    for (sky, mut visibility) in &mut skies {
        visibility.set_if_neq(*shown);
        if *shown == Visibility::Hidden {
            all_settled = false;
            continue;
        }
        let Some(current) = sky_materials.get(&sky.0).map(|m| m.settings) else {
            all_settled = false;
            continue;
        };
        // Fully shaded once the settings have taken most of the hero's place.
        let hero = panel.size().y * panel.inverse_scale_factor() * 0.45;
        let next = advance(
            current,
            launcher.expansion(),
            scroll.0.y / hero.max(1.0),
            motion.0,
            time.delta_secs().min(MAX_STEP_SECONDS),
        );
        mood.set_if_neq(Mood(next.x));
        // Writing a material uploads it again, so leave settled ones alone.
        if next == current {
            continue;
        }
        all_settled = false;
        if let Some(mut material) = sky_materials.get_mut(&sky.0) {
            material.settings = next;
            if !motion.0 {
                material.look = Vec4::ZERO;
            }
        }
        for logo in &logos {
            let settings = Vec4::new(next.w, next.z, 0.0, 0.0);
            if logo_materials
                .get(&logo.0)
                .is_some_and(|m| m.settings != settings)
                && let Some(mut material) = logo_materials.get_mut(&logo.0)
            {
                material.settings = settings;
            }
        }
    }
    if settled.0 != all_settled {
        settled.0 = all_settled;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entrance_and_mood_change_finish_and_then_settle() {
        let mut settings = advance(Vec4::ZERO, true, 0.0, true, 0.05);
        assert_eq!(settings.x, 1.0, "the first frame starts in the mood");
        assert!(settings.z > 0.0 && settings.z < 1.0);
        settings = advance(settings, false, 0.0, true, 0.05);
        assert!(
            settings.x > 0.0 && settings.x < 1.0,
            "the mood crosses over"
        );
        for _ in 0..60 {
            settings = advance(settings, false, 0.0, true, 0.05);
        }
        assert_eq!(settings, Vec4::new(0.0, 0.0, 1.0, 1.0));
        assert_eq!(advance(settings, false, 0.0, true, 0.05), settings);
    }

    #[test]
    fn reduced_motion_shows_the_finished_picture_at_once() {
        let settings = advance(Vec4::ZERO, true, 0.0, false, 0.0);
        assert_eq!(settings, Vec4::new(1.0, 0.0, 1.0, 0.0));
        assert_eq!(advance(settings, false, 0.0, false, 0.0).x, 0.0);
    }

    #[test]
    fn scroll_shade_is_bounded() {
        assert_eq!(advance(Vec4::ZERO, true, 9.0, true, 0.0).y, 1.0);
        assert_eq!(advance(Vec4::ZERO, true, -1.0, true, 0.0).y, 0.0);
    }
}
