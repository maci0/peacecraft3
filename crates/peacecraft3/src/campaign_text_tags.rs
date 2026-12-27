//! Floating `CTextTag` layout and world-to-viewport projection.
//!
//! Consumes live tags from [`pcx_play::playercolor_host::ObjectHost::text_tags`]
//! without owning or rendering UI nodes yet. Executable-established defaults
//! and pool limits follow Legacy `Warcraft III.exe` 1.29.2.9231
//! (`SHA-256 3f2ed0120d80578bf07e4423296dade1adfb959d59a2d20a7584224559570eed`,
//! `0x48eac0 -> 0x4e7e00 -> 0x96d8a0`, `0x4e5d10`, `0x7e2d90`, `0x7e2ae0`, `#493`).
//! The font path is always read from `UI\war3skins.txt`'s `TextTagFont` key.
//! Horizontal/vertical alignment (`align=2` in `0x7e2d90`) remains unverified
//! inference and is not hard-coded as a native enum claim.
use crate::campaign_hud::upper_buttons::{skin_file, text};
use crate::menu_skin::SkinTable;
use bevy::{camera::RenderTarget, ecs::system::SystemParam, prelude::*};
use pcx_play::{
    map_startup_host::MapStartupHost,
    playercolor_host::{ObjectHost, TextTag},
};
use pcx_script::HandleId;
use peacecraft3::{
    browser_configuration::SelectedMapSources, campaign_camera::CampaignCamera,
    map_requests::MapRequests, map_script_session::MapScriptSession,
};
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

const SKIN: &str = r"UI\war3skins.txt";
pub(crate) const TEXT_TAG_FONT_KEY: &str = "TextTagFont";
/// `CTextTag` pool capacity (`0x64`) in `0x96d8a0` / `0x96dbb0` / `0x96eda0`.
pub(crate) const POOL_LIMIT: usize = 100;
/// Executable-initialized `CTextTag` defaults (`0x4e5d10`, `0x48eac0 -> 0x96d8a0`).
pub(crate) const DEFAULT_HEIGHT: f32 = 0.05;
pub(crate) const DEFAULT_COLOR: [u8; 4] = [255, 255, 255, 255];
pub(crate) const DEFAULT_LIFESPAN: f32 = 100.0;
pub(crate) const DEFAULT_FADEPOINT: f32 = 90.0;
pub(crate) const DEFAULT_PERMANENT: bool = true;
pub(crate) const DEFAULT_VISIBLE: bool = true;
pub(crate) const DEFAULT_SUSPENDED: bool = false;
/// Drop shadow offset in WC3 `0.8 x 0.6` UI frame units and color (`0x7e2ae0`).
pub(crate) const SHADOW_OFFSET_UI: [f32; 2] = [0.0015, -0.0015];
pub(crate) const SHADOW_COLOR: [u8; 4] = [0, 0, 0, 255];
const UI_EXTENT: [f32; 2] = [0.8, 0.6];

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResolvedTextTag {
    pub id: HandleId,
    pub text: String,
    pub screen_pos: [f32; 2],
    pub shadow_offset_px: [f32; 2],
    pub font_px: f32,
    pub color: [u8; 4],
    pub shadow_color: [u8; 4],
    pub age: f32,
}

#[derive(Resource, Default)]
pub(crate) struct CampaignTextTags {
    witness: Option<Weak<()>>,
    font_attempted: bool,
    pub font_path: Option<String>,
    pub projected: Vec<ResolvedTextTag>,
    /// Accumulated wall-clock age/drift since each tag was last mutated.
    seen_age: HashMap<HandleId, f32>,
    pub last_error: Option<String>,
}

#[derive(SystemParam)]
struct Inputs<'w, 's> {
    sources: Res<'w, SelectedMapSources>,
    requests: Res<'w, MapRequests>,
    camera: Res<'w, CampaignCamera>,
    time: Res<'w, Time>,
    cameras: Query<
        'w,
        's,
        (
            &'static Camera,
            &'static RenderTarget,
            &'static GlobalTransform,
        ),
        With<Camera3d>,
    >,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<CampaignTextTags>()
        .add_systems(Update, refresh);
}

/// Resolve the authored `TextTagFont` path from `UI\war3skins.txt`.
pub(crate) fn resolve_font_path(skin: &SkinTable, sections: &[String]) -> Result<String, String> {
    skin_file(skin, sections, TEXT_TAG_FONT_KEY)
}

/// Linear fade factor matching `permanent`, `fadepoint`, and `lifespan`.
pub(crate) fn effective_alpha_factor(
    permanent: bool,
    age: f32,
    fadepoint: f32,
    lifespan: f32,
) -> f32 {
    if !permanent && age >= lifespan {
        return 0.0;
    }
    if permanent || age <= fadepoint {
        return 1.0;
    }
    let span = lifespan - fadepoint;
    if !span.is_finite() || span <= 0.0 {
        return 0.0;
    }
    ((lifespan - age) / span).clamp(0.0, 1.0)
}

/// Convert the WC3 UI-unit drop-shadow offset (`+0.0015, -0.0015`) into
/// top-down viewport pixels (WC3 UI Y is bottom-up).
pub(crate) fn shadow_offset_px(viewport: [f32; 2]) -> [f32; 2] {
    [
        SHADOW_OFFSET_UI[0] / UI_EXTENT[0] * viewport[0],
        -SHADOW_OFFSET_UI[1] / UI_EXTENT[1] * viewport[1],
    ]
}

/// Convert WC3 UI text height into viewport pixels (`height / 0.6 * viewport_h`).
pub(crate) fn font_height_px(height: f32, viewport_h: f32) -> f32 {
    (height / UI_EXTENT[1] * viewport_h).max(0.0)
}

/// Resolve one [`TextTag`] into viewport layout coordinates.
pub(crate) fn project_tag(
    id: HandleId,
    tag: &TextTag,
    viewport: [f32; 2],
    elapsed_secs: f32,
    lookup_unit: impl Fn(HandleId) -> Option<[f32; 2]>,
    lookup_ground_z: impl Fn(f32, f32) -> f32,
    project_world: impl Fn(Vec3) -> Option<Vec2>,
) -> Option<ResolvedTextTag> {
    if !viewport[0].is_finite()
        || !viewport[1].is_finite()
        || viewport[0] <= 0.0
        || viewport[1] <= 0.0
    {
        return None;
    }
    let visible = tag.visible.unwrap_or(DEFAULT_VISIBLE);
    if !visible {
        return None;
    }
    let raw_text = tag.text.as_ref()?;
    if raw_text.is_empty() {
        return None;
    }
    let permanent = tag.permanent.unwrap_or(DEFAULT_PERMANENT);
    let suspended = tag.suspended.unwrap_or(DEFAULT_SUSPENDED);
    let base_age = tag.age.unwrap_or(0.0);
    let lifespan = tag.lifespan.unwrap_or(DEFAULT_LIFESPAN);
    let fadepoint = tag.fadepoint.unwrap_or(DEFAULT_FADEPOINT);
    let drift_secs = if suspended {
        0.0
    } else {
        elapsed_secs.max(0.0)
    };
    let age = base_age + drift_secs;
    let alpha_factor = effective_alpha_factor(permanent, age, fadepoint, lifespan);
    if alpha_factor <= 0.0 {
        return None;
    }
    let (mut x, mut y, z) = match tag.unit_anchor {
        Some((unit, z_offset)) => {
            let [ux, uy] = lookup_unit(unit)?;
            (ux, uy, lookup_ground_z(ux, uy) + z_offset)
        }
        None => {
            let [px, py, pz] = tag.pos.unwrap_or([0.0, 0.0, 0.0]);
            (px, py, lookup_ground_z(px, py) + pz)
        }
    };
    let [vx, vy] = tag.velocity.unwrap_or([0.0, 0.0]);
    x += vx * drift_secs;
    y += vy * drift_secs;
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return None;
    }
    // WC3 world (x, y, z) maps to Bevy world (x, z, -y).
    let screen = project_world(Vec3::new(x, z, -y))?;
    if !screen.x.is_finite() || !screen.y.is_finite() {
        return None;
    }
    let base_color = tag.color.unwrap_or(DEFAULT_COLOR);
    let alpha = (f32::from(base_color[3]) * alpha_factor).round() as u8;
    let shadow_alpha = (f32::from(SHADOW_COLOR[3]) * alpha_factor).round() as u8;
    let height = tag.height.unwrap_or(DEFAULT_HEIGHT);
    Some(ResolvedTextTag {
        id,
        text: String::from_utf8_lossy(raw_text.as_bytes()).into_owned(),
        screen_pos: [screen.x, screen.y],
        shadow_offset_px: shadow_offset_px(viewport),
        font_px: font_height_px(height, viewport[1]),
        color: [base_color[0], base_color[1], base_color[2], alpha],
        shadow_color: [
            SHADOW_COLOR[0],
            SHADOW_COLOR[1],
            SHADOW_COLOR[2],
            shadow_alpha,
        ],
        age,
    })
}

/// Project all live tags from `objects`, capped at [`POOL_LIMIT`].
pub(crate) fn project_tags(
    objects: &ObjectHost,
    viewport: [f32; 2],
    elapsed_for: impl Fn(HandleId) -> f32,
    lookup_unit: impl Fn(HandleId) -> Option<[f32; 2]>,
    lookup_ground_z: impl Fn(f32, f32) -> f32,
    project_world: impl Fn(Vec3) -> Option<Vec2>,
) -> Vec<ResolvedTextTag> {
    objects
        .text_tags()
        .take(POOL_LIMIT)
        .filter_map(|(id, tag)| {
            project_tag(
                id,
                tag,
                viewport,
                elapsed_for(id),
                &lookup_unit,
                &lookup_ground_z,
                &project_world,
            )
        })
        .collect()
}

fn same_session(a: Option<&Weak<()>>, b: Option<&Weak<()>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Weak::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn refresh(
    mut state: ResMut<CampaignTextTags>,
    inputs: Inputs,
    mut session: ResMut<MapScriptSession<MapStartupHost>>,
) {
    let witness = session.session_witness();
    if !same_session(state.witness.as_ref(), witness.as_ref()) {
        *state = CampaignTextTags {
            witness,
            ..default()
        };
    }
    let admitted_reader =
        if state.font_path.is_none() && !state.font_attempted {
            match (session.context(), inputs.requests.bindings.as_ref()) {
                (Some(context), Some(bindings))
                    if inputs
                        .requests
                        .admission
                        .shared_context()
                        .as_ref()
                        .is_some_and(|selected| Arc::ptr_eq(selected, context))
                        && inputs.requests.published_receipts.as_ref().is_some_and(
                            |published| Arc::ptr_eq(published, &bindings.receipts),
                        ) =>
                {
                    inputs.sources.for_receipts(&bindings.receipts)
                }
                _ => None,
            }
        } else {
            None
        };
    let Some(host) = session.host() else {
        state.projected.clear();
        return;
    };
    let objects = host.objects();
    if objects.text_tags().next().is_none() {
        state.projected.clear();
        state.seen_age.clear();
        return;
    }
    if let Some(reader) = admitted_reader {
        state.font_attempted = true;
        let mut receipts = Vec::new();
        let result = text(&reader, SKIN, &mut receipts)
            .and_then(|skin_text| SkinTable::parse(&skin_text).map_err(|e| e.to_string()))
            .and_then(|skin| {
                let race = objects
                    .local_race_preference_constant()
                    .map_err(|e| e.to_string())?;
                let sections = crate::campaign_hud::race_sections(&skin, race)?;
                resolve_font_path(&skin, &sections)
            });
        match result {
            Ok(path) => state.font_path = Some(path),
            Err(error) => {
                warn!("text tag font: {error}");
                state.last_error = Some(error);
            }
        }
    }
    if !inputs.camera.active() {
        state.projected.clear();
        return;
    }
    let Some((camera, _, transform)) = inputs
        .cameras
        .iter()
        .find(|(cam, target, _)| cam.is_active && matches!(target, RenderTarget::Window(_)))
    else {
        state.projected.clear();
        return;
    };
    let Some(size) = camera.logical_viewport_size() else {
        state.projected.clear();
        return;
    };
    let dt = inputs.time.delta_secs();
    let CampaignTextTags {
        seen_age,
        projected,
        ..
    } = &mut *state;
    let mut live_ids = Vec::new();
    for (id, tag) in objects.text_tags().take(POOL_LIMIT) {
        live_ids.push(id);
        let entry = seen_age.entry(id).or_insert(0.0);
        if !tag.suspended.unwrap_or(DEFAULT_SUSPENDED) {
            *entry += dt;
        }
    }
    seen_age.retain(|id, _| live_ids.contains(id));
    *projected = project_tags(
        objects,
        [size.x, size.y],
        |id| seen_age.get(&id).copied().unwrap_or(0.0),
        |unit| objects.executed_unit(unit).ok().and_then(|u| u.position),
        |_x, _y| 0.0,
        |world| camera.world_to_viewport(transform, world).ok(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcx_play::playercolor_host::TextTag;

    fn sample_id() -> HandleId {
        HandleId::new(std::num::NonZeroU64::new(1).unwrap())
    }

    #[test]
    fn fade_curve_handles_permanent_before_fadepoint_mid_fade_and_expired() {
        assert_eq!(effective_alpha_factor(true, 999.0, 90.0, 100.0), 1.0);
        assert_eq!(effective_alpha_factor(false, 50.0, 90.0, 100.0), 1.0);
        assert!((effective_alpha_factor(false, 95.0, 90.0, 100.0) - 0.5).abs() < 1e-6);
        assert_eq!(effective_alpha_factor(false, 100.0, 90.0, 100.0), 0.0);
        assert_eq!(effective_alpha_factor(false, 120.0, 90.0, 100.0), 0.0);
        assert_eq!(effective_alpha_factor(false, 95.0, 90.0, 90.0), 0.0);
    }

    #[test]
    fn defaults_and_shadow_offset_match_create_text_tag_contract() {
        let tag = TextTag {
            text: Some(b"Crit!".to_vec().into()),
            ..Default::default()
        };
        let resolved = project_tag(
            sample_id(),
            &tag,
            [800.0, 600.0],
            0.0,
            |_| None,
            |_, _| 12.0,
            |w| Some(Vec2::new(w.x + 10.0, w.y + 20.0)),
        )
        .expect("default tag should remain visible");
        assert_eq!(resolved.text, "Crit!");
        assert_eq!(resolved.screen_pos, [10.0, 32.0]);
        assert!((resolved.shadow_offset_px[0] - 1.5).abs() < 1e-5);
        assert!((resolved.shadow_offset_px[1] - 1.5).abs() < 1e-5);
        assert!((resolved.font_px - 50.0).abs() < 1e-4);
        assert_eq!(resolved.color, DEFAULT_COLOR);
        assert_eq!(resolved.shadow_color, SHADOW_COLOR);
    }

    #[test]
    fn velocity_drift_and_visibility_respect_flags() {
        let unit = sample_id();
        let active = TextTag {
            text: Some(b"+10".to_vec().into()),
            unit_anchor: Some((unit, 40.0)),
            velocity: Some([5.0, -2.0]),
            permanent: Some(false),
            fadepoint: Some(1.0),
            lifespan: Some(3.0),
            color: Some([255, 220, 0, 200]),
            ..Default::default()
        };
        let got = project_tag(
            sample_id(),
            &active,
            [1280.0, 960.0],
            2.0,
            |id| (id == unit).then_some([100.0, 200.0]),
            |_, _| 5.0,
            |w| Some(Vec2::new(w.x, w.y - w.z)),
        )
        .expect("mid-fade tag visible");
        // x = 100 + 5*2 = 110, y = 200 + (-2)*2 = 196 => Bevy (110, 45, -196)
        assert_eq!(got.screen_pos, [110.0, 241.0]);
        assert_eq!(got.color, [255, 220, 0, 100]);
        assert_eq!(got.shadow_color, [0, 0, 0, 128]);

        let mut suspended = active.clone();
        suspended.suspended = Some(true);
        let frozen = project_tag(
            sample_id(),
            &suspended,
            [1280.0, 960.0],
            2.0,
            |id| (id == unit).then_some([100.0, 200.0]),
            |_, _| 5.0,
            |w| Some(Vec2::new(w.x, w.y - w.z)),
        )
        .expect("suspended tag stays at initial age");
        assert_eq!(frozen.screen_pos, [100.0, 245.0]);
        assert_eq!(frozen.color[3], 200);

        let mut hidden = active.clone();
        hidden.visible = Some(false);
        assert!(
            project_tag(
                sample_id(),
                &hidden,
                [800.0, 600.0],
                0.0,
                |_| Some([0., 0.]),
                |_, _| 0.,
                |_| Some(Vec2::ZERO)
            )
            .is_none()
        );

        let mut empty = active;
        empty.text = Some(Vec::new().into());
        assert!(
            project_tag(
                sample_id(),
                &empty,
                [800.0, 600.0],
                0.0,
                |_| Some([0., 0.]),
                |_, _| 0.,
                |_| Some(Vec2::ZERO)
            )
            .is_none()
        );
    }

    #[test]
    fn resolve_font_path_reads_text_tag_font_from_skin_table_and_refuses_missing() {
        let skin = SkinTable::parse("[Default]\nTextTagFont=Fonts\\SyntheticTag.ttf\n").unwrap();
        let sections = vec!["Default".to_string()];
        assert_eq!(
            resolve_font_path(&skin, &sections).unwrap(),
            r"Fonts\SyntheticTag.ttf"
        );
        let empty = SkinTable::parse("[Default]\n").unwrap();
        assert!(resolve_font_path(&empty, &sections).is_err());
    }
}
