//! The original `MainMenu3d` animated background, from the shipped model.
//!
//! Everything here reads the model the game ships at
//! `UI\Glues\MainMenu\MainMenu3d\MainMenu3d.mdx` — its own geometry, its own
//! camera, its own lights, its own texture list and its authored sequences.
//! Nothing is substituted: a piece this module cannot read is reported as a
//! gap, never replaced with an invented effect.
//!
//! ## What the model actually is (measured)
//!
//! ```text
//! chunks   BONE CAMS EVTS GEOA GEOS GLBS HELP LITE MODL MTLS PIVT PRE2 SEQS TEXS TXAN VERS
//! GEOS     33 geosets, 9,307 vertices
//! MTLS     31 materials
//! TEXS     33 textures, one `Stand` clip
//! SEQS     Stand 0..16667 (16,667 ms, looping), Stand 19833..36500 (loop),
//!          Stand Alternate 36933..53600 (loop), Morph Alternate 67700..69767
//! ```
//!
//! Glue entry selects its idle clip. Campaign entry plays `Birth` once and then
//! the selected `Stand`; materials, camera and lighting share that local clock,
//! while particles and global sequences retain monotonic elapsed time.
//!
//! ## Known fidelity gaps, stated rather than papered over
//!
//! * **Checked root-only `PRE2` profiles bind source heads/tails.** Unsupported
//!   profiles report once and retain geometry; RNG, lighting, camera-vector and
//!   phase conventions still require renderer acceptance.
//! * **First-layer `TXAN` translation only.** Checked KTAT tracks drive absolute
//!   material UV transforms; rotation, scale and multiple UV sets refuse.
//!   XY projection follows retained renderer references, not native runtime
//!   proof; see `menu-texture-animation.md` for the source/evidence boundary.
//!   GEOA/KMTA opacity and GEOA static colour/KGAC RGB are applied by authored
//!   geoset/layer IDs and clocks.
//!   Joint tracks also use authored `GLBS` durations on a separate elapsed clock.
//!   First-layer KMTF texture selection binds authored TEXS images and samplers
//!   at spawn and advances on the selected local clip or independent elapsed clock.
//! * **One texture layer per material.** Each of the scene's 31 materials
//!   carries exactly one `LAYS` layer, so this costs nothing here, but a model
//!   with a multi-layer material (the format allows several, drawn over each
//!   other) would only have its first drawn. The counts are asserted in the
//!   tests, so a model that changes that fails rather than silently loses a
//!   layer.
//! * **Back-face culling is off, because which flags bit means `TwoSided` is
//!   not established here.** The scene's layers carry `0x00`, `0x10`, `0x21`,
//!   `0x90` and `0xA1`; none of those is proven to be the two-sided bit, and
//!   guessing would make a geoset disappear entirely rather than merely shade
//!   differently. Nothing is culled until that bit is measured.
//! * **`unlit` and the blend are the layer's own**, read from its `filterMode`
//!   and `shadingFlags` words. The shared menu material completes the base
//!   StandardMaterial mapping; remaining approximations are reported in
//!   [`SceneInfo::blend_gaps`]:
//!   * `filterMode 1` (`Transparent`) uses `AlphaMode::Mask(0.75)` as an
//!     explicit reconstruction convention from primary MDX renderers. Cutoff,
//!     blend/depth and composed-alpha behavior are not certified native parity;
//!     see `docs/re-notes/menu-alpha-test.md` for evidence and remaining limits.
//!   * `filterMode 3` uses source-alpha addition, qualified at a retained native
//!     model draw. Mode 4 retains its existing Add path. Framebuffer alpha,
//!     fragment cutoff and complete native input parity remain open; see
//!     `menu-additive-blending.md`.
//!   * `filterMode 6` (`Modulate2x`) has no equivalent and draws opaque.
//!
//!   `filterMode 5` (`Modulate`) maps to `AlphaMode::Multiply`, which Bevy does
//!   have (`BLEND_MULTIPLY`); no material in this scene uses it.
//! * **Lighting uses the selected client profile and authored point lights.**
//!   Source colour/intensity and discrete visibility tracks feed vertex colours.
//!   Unsupported light transforms/kinds refuse; full native normal, hardware
//!   policy and rendered-lighting parity remain open.
//! * The background's logical camera aspect survives target resize, with its
//!   source angle normalized by the logical rectangle diagonal. TFT pose/clip/
//!   topology and context draws support this rule; final native presentation
//!   scaling and cross-mode parity remain unverified. Camera tracks stay static.

#[cfg(test)]
#[path = "menu_particle_tests.rs"]
pub(crate) mod particle_tests;
#[path = "menu_particles.rs"]
pub(crate) mod particles;
pub use particles::{ParticleMaterial, ParticleMaterialPlugin};

use crate::menu_material::MenuMaterial;

use bevy::{
    camera::{CameraProjection, SubCameraView},
    core_pipeline::tonemapping::{DebandDither, Tonemapping},
    math::Vec3A,
    platform::time::Instant,
    prelude::*,
};

/// The original background uses a logical camera rectangle across the full target.
#[derive(Clone, Debug)]
pub(crate) struct MenuCameraProjection(PerspectiveProjection);

pub(crate) fn source_camera_pose(
    eye: [f32; 3],
    target: [f32; 3],
) -> Result<Transform, &'static str> {
    let eye = Vec3::from(eye);
    let target = Vec3::from(target);
    if !eye.is_finite() || !target.is_finite() {
        return Err("nonfinite source camera pose");
    }
    let direction = (target - eye)
        .try_normalize()
        .ok_or("unrepresentable source camera direction")?;
    if direction.cross(Vec3::Z).try_normalize().is_none() {
        return Err("source camera direction is parallel to its Z-up axis");
    }
    Ok(Transform::from_translation(eye).looking_at(target, Vec3::Z))
}

fn animated_camera_pose(
    plan: &pcx_gfx::mdx_camera::CameraPlan,
    frame: u32,
    elapsed_ms: u64,
) -> Result<Transform, &'static str> {
    let pose = plan.sample(frame, elapsed_ms)?;
    let mut transform = source_camera_pose(pose.eye, pose.target)?;
    transform.rotation *= Quat::from_rotation_z(pose.roll);
    Ok(transform)
}

impl MenuCameraProjection {
    pub(crate) fn checked(
        source_angle: f32,
        logical_size: [f32; 2],
        near: f32,
        far: f32,
    ) -> Result<Self, &'static str> {
        if !source_angle.is_finite() || source_angle <= 0.0 || source_angle >= std::f32::consts::PI
        {
            return Err("invalid source camera angle");
        }
        if logical_size.iter().any(|x| !x.is_finite() || *x <= 0.0) {
            return Err("invalid authored logical rectangle");
        }
        if !near.is_finite() || !far.is_finite() || near <= 0.0 || far <= near {
            return Err("invalid source camera clip pair");
        }
        let aspect_ratio = logical_size[0] / logical_size[1];
        let fov = source_angle / (aspect_ratio * aspect_ratio + 1.0).sqrt();
        if !aspect_ratio.is_finite() || aspect_ratio <= 0.0 || !fov.is_finite() || fov <= 0.0 {
            return Err("unrepresentable authored projection");
        }
        let projection = PerspectiveProjection {
            fov,
            aspect_ratio,
            near,
            far,
            near_clip_plane: Vec4::new(0.0, 0.0, -1.0, -near),
        };
        if !projection.get_clip_from_view().is_finite() {
            return Err("unrepresentable authored projection matrix");
        }
        Ok(Self(projection))
    }
}

impl CameraProjection for MenuCameraProjection {
    fn get_clip_from_view(&self) -> Mat4 {
        self.0.get_clip_from_view()
    }

    fn get_clip_from_view_for_sub(&self, sub_view: &SubCameraView) -> Mat4 {
        let full = sub_view.full_size.as_vec2();
        let size = sub_view.size.as_vec2();
        assert!(full.cmpgt(Vec2::ZERO).all() && size.cmpgt(Vec2::ZERO).all());
        assert!(sub_view.offset.is_finite());
        let scale = full / size;
        let offset = (full - 2.0 * sub_view.offset - size) / size;
        // Crop normalized logical clip coordinates; Bevy's helper reintroduces physical aspect.
        Mat4::from_scale_rotation_translation(
            Vec3::new(scale.x, scale.y, 1.0),
            Quat::IDENTITY,
            Vec3::new(offset.x, -offset.y, 0.0),
        ) * self.get_clip_from_view()
    }

    fn update(&mut self, _width: f32, _height: f32) {
        // Target resize stretches the authored view without changing its logical frustum.
    }

    fn far(&self) -> f32 {
        self.0.far()
    }

    fn get_frustum_corners(&self, z_near: f32, z_far: f32) -> [Vec3A; 8] {
        self.0.get_frustum_corners(z_near, z_far)
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;

    fn synthetic() -> MenuCameraProjection {
        MenuCameraProjection::checked(0.89, [3.0, 7.0], 7.0, 311.0).unwrap()
    }

    #[test]
    fn source_pose_is_preserved_and_malformed_directions_do_not_get_fallbacks() {
        let eye = [7.0, 3.0, 11.0];
        let target = [-2.0, 5.0, 19.0];
        let pose = source_camera_pose(eye, target).unwrap();
        assert_eq!(pose.translation, Vec3::from(eye));
        assert!(
            pose.forward()
                .as_vec3()
                .abs_diff_eq((Vec3::from(target) - Vec3::from(eye)).normalize(), 1e-6)
        );
        for (eye, target) in [
            ([0.0; 3], [0.0; 3]),
            ([0.0; 3], [0.0, 0.0, 1.0]),
            ([0.0; 3], [0.0, 0.0, -1.0]),
            ([f32::NAN, 0.0, 0.0], [1.0; 3]),
            ([0.0; 3], [f32::INFINITY; 3]),
            ([-f32::MAX; 3], [f32::MAX; 3]),
        ] {
            assert!(source_camera_pose(eye, target).is_err());
        }
    }

    #[test]
    fn source_angles_and_logical_rectangles_derive_both_transverse_scales() {
        for angle in [0.37_f32, 0.89, 1.53] {
            for size in [[0.23_f32, 0.71], [0.55, 0.55], [0.91, 0.31]] {
                let p = MenuCameraProjection::checked(angle, size, 7.0, 311.0).unwrap();
                let ratio = f64::from(size[0]) / f64::from(size[1]);
                let y = 1.0 / (f64::from(angle) / (2.0 * (1.0 + ratio * ratio).sqrt())).tan();
                let m = p.get_clip_from_view();
                assert!((f64::from(m.x_axis.x) / (y / ratio) - 1.0).abs() < 4e-7);
                assert!((f64::from(m.y_axis.y) / y - 1.0).abs() < 4e-7);
            }
        }
    }

    #[test]
    fn resize_retains_logical_frustum_and_source_clips_through_dynamic_projection() {
        let original = synthetic();
        let expected = original.get_clip_from_view();
        let corners = original.get_frustum_corners(-7.0, -311.0);
        let mut dynamic = Projection::custom(original);
        for (width, height) in [(400.0, 900.0), (1280.0, 1024.0), (1900.0, 600.0)] {
            dynamic.update(width, height);
            assert_eq!(dynamic.get_clip_from_view(), expected);
            assert_eq!(dynamic.get_frustum_corners(-7.0, -311.0), corners);
            assert_eq!(dynamic.far(), 311.0);
            assert!((expected.project_point3(Vec3::new(0.0, 0.0, -7.0)).z - 1.0).abs() < 1e-6);
        }
        assert_eq!(synthetic().0.near_clip_plane.w, -7.0);
    }

    #[test]
    fn frustum_corners_and_far_culling_follow_logical_projection() {
        let p = synthetic();
        let matrix = p.get_clip_from_view();
        for (i, corner) in p.get_frustum_corners(-7.0, -311.0).iter().enumerate() {
            let ndc = matrix.project_point3((*corner).into());
            let expected = [(1.0, -1.0), (1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0)][i % 4];
            assert!((ndc.x - expected.0).abs() < 1e-6);
            assert!((ndc.y - expected.1).abs() < 1e-6);
        }
        let frustum = p.compute_frustum(&GlobalTransform::IDENTITY);
        let far = &frustum.half_spaces[5];
        assert!((far.normal().dot(Vec3A::new(0.0, 0.0, -311.0)) + far.d()).abs() < 1e-4);
        assert!(far.normal().dot(Vec3A::new(0.0, 0.0, -312.0)) + far.d() < 0.0);
    }

    #[test]
    fn subviews_crop_logical_coordinates_even_on_wide_physical_targets() {
        let p = synthetic();
        let whole = SubCameraView {
            full_size: UVec2::new(1800, 600),
            size: UVec2::new(1800, 600),
            offset: Vec2::ZERO,
        };
        assert_eq!(p.get_clip_from_view_for_sub(&whole), p.get_clip_from_view());
        let sub = SubCameraView {
            full_size: whole.full_size,
            size: UVec2::new(900, 300),
            offset: Vec2::new(900.0, 0.0),
        };
        let crop = p.get_clip_from_view_for_sub(&sub);
        let inv = p.get_clip_from_view().inverse();
        for (full_ndc, expected) in [
            (Vec3::new(0.0, 0.0, 0.4), Vec2::new(-1.0, -1.0)),
            (Vec3::new(1.0, 1.0, 0.4), Vec2::ONE),
            (Vec3::new(0.5, 0.5, 0.4), Vec2::ZERO),
        ] {
            let ndc = crop.project_point3(inv.project_point3(full_ndc));
            assert!(ndc.truncate().abs_diff_eq(expected, 2e-6));
            assert!((ndc.z - full_ndc.z).abs() < 1e-6);
        }
    }

    #[test]
    fn derived_projection_is_scale_invariant_and_rejects_malformed_inputs() {
        assert_eq!(
            MenuCameraProjection::checked(0.89, [6.0, 14.0], 7.0, 311.0)
                .unwrap()
                .get_clip_from_view(),
            synthetic().get_clip_from_view()
        );
        for angle in [0.0, -1.0, f32::NAN, f32::INFINITY, std::f32::consts::PI] {
            assert!(MenuCameraProjection::checked(angle, [3.0, 7.0], 7.0, 311.0).is_err());
        }
        for size in [
            [0.0, 1.0],
            [1.0, 0.0],
            [f32::NAN, 1.0],
            [1.0, f32::INFINITY],
            [f32::MAX, f32::MIN_POSITIVE],
            [f32::MIN_POSITIVE, f32::MAX],
        ] {
            assert!(MenuCameraProjection::checked(0.89, size, 7.0, 311.0).is_err());
        }
        for (near, far) in [
            (0.0, 1.0),
            (1.0, 1.0),
            (2.0, 1.0),
            (f32::NAN, 3.0),
            (1.0, f32::INFINITY),
        ] {
            assert!(MenuCameraProjection::checked(0.89, [3.0, 7.0], near, far).is_err());
        }
    }
}

/// The model this module renders.
pub const SCENE_ART: &str = r"UI\Glues\MainMenu\MainMenu3d\MainMenu3d.mdx";

/// The served name of the model itself.
///
/// The scene needs its geometry, not only its textures, and a browser cannot
/// read the install; `web/loader.js` registers the extracted model under this
/// name and the launcher reads it back with
/// `mainmenu::art_bytes_named(install, SCENE_ART, MODEL_SERVED_NAME)`.
pub const MODEL_SERVED_NAME: &str = "menu3d/mainmenu3d.mdx";

/// The subdirectory the scene's textures are served under in a browser.
///
/// A browser cannot read the install, so the 33 textures the model names are
/// extracted next to the page and registered under
/// `menu3d/<lowercased file name>`. [`texture_served_name_in`] is the single place
/// that mapping is defined, and `web/loader.js` mirrors it.
pub const TEXTURE_DIR: &str = "menu3d";

/// The expansion scene and its browser namespace, separate from RoC's textures.
pub fn scene_source(expansion: bool) -> (&'static str, &'static str, &'static str) {
    if expansion {
        (
            r"UI\Glues\MainMenu\MainMenu3D_Exp\MainMenu3D_Exp.mdx",
            "menu3d-exp/mainmenu3d_exp.mdx",
            "menu3d-exp",
        )
    } else {
        (SCENE_ART, MODEL_SERVED_NAME, TEXTURE_DIR)
    }
}

/// The selected background model belongs to the supplied skin table. The
/// `scene_source` tuple remains a compatibility transport namespace only.
pub fn skin_scene_source(
    skin: &crate::menu_skin::SkinTable,
    expansion: bool,
) -> Result<String, crate::menu_skin::SkinError> {
    let key = format!("GlueSpriteLayerBackground_V{}", u32::from(expansion));
    let file = match skin.unique_file(&key) {
        Ok(binding) => binding,
        Err(crate::menu_skin::SkinError::UnknownFace(_)) if !expansion => {
            skin.unique_file("GlueSpriteLayerBackground")?
        }
        Err(error) => return Err(error),
    }
    .file;
    Ok(
        match file.len().checked_sub(4).and_then(|at| file.get(at..)) {
            Some(ext) if ext.eq_ignore_ascii_case(".mdl") => {
                format!("{}.mdx", &file[..file.len() - 4])
            }
            _ => file,
        },
    )
}

/// What one material layer's flags mean for a Bevy [`StandardMaterial`].
///
/// Read from the layer's own words, whose positions are measured:
///
/// ```text
/// LAYS+12  word 12   the blend the layer draws with (0..6; called `shader_id`
///                    in `pcx-mdl`, which names it `filterMode` in the format)
/// LAYS+16  word 16   a bitmask (called `blend_mode` in `pcx-mdl`, `shadingFlags`
///                    in the format)
/// LAYS+32  f32       static alpha
/// ```
///
/// The two words are named the other way round in `pcx-mdl` than in the format.
/// The values decide it: the `+12` word only ever reads 0..4 here, which is the
/// `filterMode` range, while `+16` reads `0x10`, `0x21`, `0x90`, `0xA1` — a
/// bitmask, so `shadingFlags`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LayerFlags {
    /// True when `shadingFlags` bit 0 is set: the original draws this unlit.
    pub unshaded: bool,
    /// The blending the layer asks for.
    pub alpha_mode: AlphaMode,
    /// The layer's static alpha. `1.0` when the layer has none.
    pub alpha: f32,
    /// Remaining unsupported base blend equations.
    pub blend_gap: Option<BlendGap>,
}

/// A blend the format asks for that `StandardMaterial` cannot reproduce exactly.
///
/// Each variant names what is *different*, because "not exact" on its own is not
/// actionable; unsupported equations remain explicit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendGap {
    /// `filterMode 6`, modulate 2x: the destination is multiplied by twice the
    /// source. There is no such mode, so it draws opaque.
    Modulate2x,
}

impl BlendGap {
    /// A one-line statement of what differs, for a log or a report.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            BlendGap::Modulate2x => "filterMode 6 modulate-2x has no equivalent; draws opaque",
        }
    }
}

/// `shadingFlags` bit `0x10`: the layer is drawn from both sides.
const TWO_SIDED: u32 = 0x10;

/// Back-face culling for one layer. Bevy's default front face is counter-clockwise.
fn back_face_culling(
    shading_flags: u32,
    culls: bool,
) -> Option<bevy::render::render_resource::Face> {
    (culls && shading_flags & TWO_SIDED == 0).then_some(bevy::render::render_resource::Face::Back)
}

/// Maps a format `filterMode` word onto Bevy's blending, and says where the two
/// differ.
///
/// The format's modes and their D3D blend states:
///
/// ```text
/// 0  None          opaque
/// 1  Transparent   alpha test -- opaque or discarded, no partial coverage
/// 2  Blend         SRC_ALPHA / ONE_MINUS_SRC_ALPHA
/// 3  Additive      SRC_ALPHA / ONE (retained original menu draw)
/// 4  AdditiveAlpha SRC_ALPHA / ONE
/// 5  Modulate      DST_COLOR / ZERO          (multiply)
/// 6  Modulate2x    DST_COLOR / SRC_COLOR      (multiply, then add both)
/// ```
///
/// Against Bevy's `AlphaMode`, verified in this tree: `Blend` is the same as
/// mode 2; `Multiply` maps to `BLEND_MULTIPLY`
/// (`bevy_pbr/src/pbr_material.rs`) and is the same as mode 5; and `Add` is
/// the observed mode-3 RGB equation: the shader premultiplies evaluated alpha
/// before ONE/ONE addition. Mode 4 retains the existing mapping; it is not newly
/// native-qualified here. Mode 6 still has no complete equivalent.
fn alpha_mode_of(filter_mode: u32) -> (AlphaMode, Option<BlendGap>) {
    match filter_mode {
        0 => (AlphaMode::Opaque, None),
        // Reconstruction convention from primary MDX renderers; see menu-alpha-test.md.
        1 => (AlphaMode::Mask(0.75), None),
        2 => (AlphaMode::Blend, None),
        3 | 4 => (AlphaMode::Add, None),
        5 => (AlphaMode::Multiply, None),
        _ => (AlphaMode::Opaque, Some(BlendGap::Modulate2x)),
    }
}

/// One material's layer flags, from the material's own record.
///
/// A material with no `LAYS` layer is unlit and opaque, which is what the
/// format says an empty record means.
#[must_use]
pub fn layer_flags(materials: &[pcx_mdl::Material], material_id: usize) -> LayerFlags {
    let Some(mat) = materials.get(material_id) else {
        return LayerFlags {
            alpha: 1.0,
            ..default()
        };
    };
    let Some(layer) = mat.tex_layers().into_iter().next() else {
        return LayerFlags {
            alpha: 1.0,
            ..default()
        };
    };
    let (alpha_mode, blend_gap) = alpha_mode_of(layer.filter_mode);
    LayerFlags {
        unshaded: layer.shading_flags & 0x01 != 0,
        alpha_mode,
        alpha: layer_static_alpha(mat).unwrap_or(1.0),
        blend_gap,
    }
}

/// The layer's static alpha, read at its true offset.
///
/// The checked decoder reads the alpha after the coordinate-id word in each
/// inclusive layer record. This renderer currently uses the first layer only;
/// Additional layers still need drawing support. First-layer and GEOA alpha
/// tracks are sampled by the scene's checked opacity plan.
#[must_use]
pub fn layer_static_alpha(mat: &pcx_mdl::Material) -> Option<f32> {
    Some(mat.checked_layers().ok()?.first()?.properties.static_alpha)
}

/// The served name for one of the scene's own texture paths.
///
/// Lower-cased so the page and this function cannot disagree about case; the
/// archives spell the same file `Wetrock1.blp` and `wetrock1.blp` in different
/// places and `browser::normalize` preserves case.
#[must_use]
#[cfg(test)]
pub fn texture_served_name(wc3_path: &str) -> String {
    texture_served_name_in(wc3_path, TEXTURE_DIR)
}

pub fn texture_served_name_in(wc3_path: &str, directory: &str) -> String {
    let file = wc3_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(wc3_path)
        .to_ascii_lowercase();
    format!("{directory}/{file}")
}

/// The texture paths the model names in its own `TEXS` chunk.
pub fn texture_paths(bytes: &[u8]) -> Result<Vec<String>, SceneError> {
    let m = pcx_mdl::Mdlx::parse(bytes).map_err(|e| SceneError::Decode(e.to_string()))?;
    let texs = m
        .textures(bytes)
        .map_err(|e| SceneError::Decode(e.to_string()))?;
    Ok(texs
        .iter()
        .map(|t| t.path.clone())
        .filter(|p| !p.is_empty())
        .collect())
}

/// The scene's own texture list.
///
/// This is the exact list `web/loader.js` registers under `menu3d/`; keeping it
/// derived from the model rather than hand-copied is what stops the two drifting.
#[cfg(test)]
pub fn texture_served_names(bytes: &[u8]) -> Vec<String> {
    texture_served_names_in(bytes, TEXTURE_DIR)
}

#[cfg(any(test, target_arch = "wasm32"))]
pub fn texture_served_names_in(bytes: &[u8], directory: &str) -> Vec<String> {
    texture_paths(bytes)
        .unwrap_or_default()
        .iter()
        .map(|p| texture_served_name_in(p, directory))
        .collect()
}

/// Loads and decodes every texture the model names.
///
/// Desktop first, browser store second — the same two sources the rest of the
/// menu art uses. A texture that cannot be read or decoded is skipped here;
/// required first-layer images are admitted by [`spawn_geosets`], which returns
/// a contextual error before spawning that model if any dependency is absent.
#[cfg(test)]
pub fn load_textures(
    desktop: Option<&std::path::Path>,
    bytes: &[u8],
) -> Vec<pcx_gfx::LoadedTexture> {
    load_textures_in(desktop, bytes, TEXTURE_DIR)
}

/// Caller memory policy, independent of authored texture dimensions.
pub const MENU_IMAGE_BYTES: usize = 256 * 1024 * 1024;

pub fn load_textures_in(
    desktop: Option<&std::path::Path>,
    bytes: &[u8],
    directory: &str,
) -> Vec<pcx_gfx::LoadedTexture> {
    let mut out = Vec::new();
    let mut remaining = MENU_IMAGE_BYTES;
    for path in texture_paths(bytes).unwrap_or_default() {
        let served = texture_served_name_in(&path, directory);
        let Some(raw) = crate::mainmenu::art_bytes_named(desktop, &path, &served) else {
            continue;
        };
        if let Ok(tex) = pcx_gfx::load_mipmapped_image_bounded(&raw, &path, remaining) {
            remaining -= tex.rgba_bytes().expect("validated mip chain");
            out.push(tex);
        }
    }
    out
}

/// Decodes the textures at `paths`, reading each through `read`. A selected source passes its
/// resolver's bytes here; installs keep [`load_textures_in`]. Any path that cannot be read or
/// decoded fails the whole list and names that path, so a partially textured model is never
/// returned.
pub fn load_textures_from_paths(
    paths: &[String],
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<pcx_gfx::LoadedTexture>, SceneError> {
    let mut out = Vec::with_capacity(paths.len());
    let mut remaining = MENU_IMAGE_BYTES;
    for path in paths {
        let raw = read(path).map_err(|e| SceneError::Decode(format!("{path}: {e}")))?;
        let texture = pcx_gfx::load_mipmapped_image_bounded(&raw, path, remaining)
            .map_err(|e| SceneError::Decode(format!("{path}: {e}")))?;
        let used = texture
            .rgba_bytes()
            .ok_or_else(|| SceneError::Decode(format!("{path}: invalid mip chain")))?;
        remaining = remaining
            .checked_sub(used)
            .ok_or_else(|| SceneError::Decode(format!("{path}: image budget exceeded")))?;
        out.push(texture);
    }
    Ok(out)
}

#[cfg(test)]
mod selected_texture_tests {
    use super::*;

    /// One 1x1 uncompressed 32-bit TGA, with its single pixel.
    fn tga(pixel: [u8; 4]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0];
        bytes.extend_from_slice(&pixel);
        bytes
    }

    #[test]
    fn same_path_from_two_sources_decodes_each_sources_own_bytes() {
        let paths = vec![r"Textures\glow.tga".to_owned()];
        let red = load_textures_from_paths(&paths, |_| Ok(tga([0, 0, 255, 255]))).unwrap();
        let blue = load_textures_from_paths(&paths, |_| Ok(tga([255, 0, 0, 255]))).unwrap();
        assert_eq!(red.len(), 1);
        assert_ne!(red[0].rgba, blue[0].rgba);
    }

    #[test]
    fn an_unreadable_path_fails_the_list_and_names_it() {
        let paths = vec![
            r"Textures\ok.tga".to_owned(),
            r"Textures\gone.tga".to_owned(),
        ];
        let err = load_textures_from_paths(&paths, |path| {
            if path.ends_with("gone.tga") {
                Err("not in selected source".to_owned())
            } else {
                Ok(tga([0, 0, 0, 255]))
            }
        })
        .unwrap_err();
        let SceneError::Decode(message) = err else {
            panic!("decode error expected");
        };
        assert!(
            message.starts_with("Textures\\gone.tga: not in selected source"),
            "{message}"
        );
    }

    #[test]
    fn undecodable_bytes_fail_with_the_path() {
        let paths = vec![r"Textures\bad.tga".to_owned()];
        let err = load_textures_from_paths(&paths, |_| Ok(vec![1, 2, 3])).unwrap_err();
        let SceneError::Decode(message) = err else {
            panic!("decode error expected");
        };
        assert!(message.starts_with("Textures\\bad.tga:"), "{message}");
    }
}

/// Validate PRE2 framing before a browser import candidate can replace its store.
#[cfg(any(test, target_arch = "wasm32"))]
pub fn particle_import_needed(source: &str, bytes: &[u8]) -> Result<bool, String> {
    let model = pcx_mdl::Mdlx::parse(bytes).map_err(|e| format!("{source}: {e}"))?;
    model
        .particles2(bytes)
        .map(|records| !records.is_empty())
        .map_err(|e| format!("{source}: PRE2: {e}"))
}

#[cfg(any(test, target_arch = "wasm32"))]
pub fn validate_particle_import(
    source: &str,
    bytes: &[u8],
    textures: &[pcx_gfx::LoadedTexture],
) -> Result<Option<String>, String> {
    let model = pcx_mdl::Mdlx::parse(bytes).map_err(|e| format!("{source}: {e}"))?;
    let runtime =
        pcx_gfx::mdx_runtime::RuntimePlan::parse(bytes).map_err(|e| format!("{source}: {e}"))?;
    let sequences = model
        .sequences(bytes)
        .map_err(|e| format!("{source}: {e}"))?;
    let clip = sequences
        .iter()
        .find(|s| s.name == "Stand" && !s.non_looping)
        .or_else(|| sequences.iter().find(|s| s.name == "Stand"))
        .or_else(|| sequences.first());
    match particles::prepare(
        source,
        &model,
        bytes,
        &runtime,
        textures,
        clip.map(|clip| {
            (
                pcx_gfx::mdx_particles::Clip {
                    interval: [clip.interval_start, clip.interval_end],
                    looping: !clip.non_looping,
                },
                None,
            )
        }),
        None,
    )
    .map_err(|e| format!("{source}: PRE2: {e}"))?
    {
        particles::Admission::Unsupported(error) => {
            Ok(Some(format!("{source}: PRE2 unsupported: {error}")))
        }
        _ => Ok(None),
    }
}

/// What [`spawn`] managed to put in the scene, and what it could not.
#[derive(Debug, Clone, Default)]
pub struct SceneInfo {
    /// Geosets spawned.
    pub geosets: usize,
    /// Bones the skeleton is built from.
    pub bones: usize,
    /// HELP nodes included in the checked transform hierarchy.
    pub helpers: usize,
    /// Lights added from the model's `LITE` chunk.
    pub lights: usize,
    /// Cameras found in the model; the first is used.
    pub cameras: usize,
    /// The clip being played.
    pub sequence: String,
    /// That clip's length in milliseconds.
    pub duration_ms: u32,
    /// Retained diagnostic field. Required first-layer image failures now return
    /// a contextual error before this model's geosets are spawned.
    pub missing_textures: Vec<String>,
    /// Unresolved base blend approximations after menu specialization.
    /// An empty list does not establish complete native material parity.
    pub blend_gaps: Vec<BlendGap>,
    /// Bone tracks that are driven by a `GLBS` global sequence rather than the
    /// `Stand` clip. These are the tracks [`tracked_pose`] exists for.
    pub global_sequence_tracks: usize,
    pub particle_emitters: usize,
    pub particle_gap: Option<String>,
}

/// Why the background could not be built.
#[derive(Debug, thiserror::Error)]
pub enum SceneError {
    /// The model did not parse.
    #[error("scene model: {0}")]
    Decode(String),
    #[error("{source_name}: {error}")]
    TextureSelection {
        source_name: String,
        #[source]
        error: pcx_gfx::mdx_texture_selection::Error,
    },
    #[error("{source_name}: {context}: {reason}")]
    TextureImage {
        source_name: String,
        context: String,
        reason: &'static str,
    },
    #[error(transparent)]
    UvTranslation(#[from] pcx_gfx::mdx_uv_translation::Error),
    #[error("{source_name}: PRE2: {error}")]
    Particles {
        source_name: String,
        #[source]
        error: Box<particles::Error>,
    },
    #[error("{source_name}: elapsed milliseconds exceed u64 clock")]
    Clock { source_name: String },
}

/// The live background: the skeleton being posed and the meshes it drives.
#[derive(Resource, Default)]
pub struct MainMenuScene {
    /// The decoded model, whose `meshes` are the rest positions.
    model: Option<pcx_gfx::LoadedModel>,
    /// Checked BONE records followed by HELP transforms, with authored IDs.
    bones: Vec<pcx_mdl::Bone>,
    /// The model's pivot table.
    pivots: Option<pcx_mdl::Pivots>,
    /// One Bevy mesh per geoset, parallel to `model.meshes`.
    handles: Vec<Handle<Mesh>>,
    opacity: Option<pcx_gfx::mdx_opacity::OpacityPlan>,
    texture_selection: Option<pcx_gfx::mdx_texture_selection::TextureSelectionPlan>,
    texture_bindings: TextureBindings,
    uv_translation: Option<pcx_gfx::mdx_uv_translation::UvTranslationPlan>,
    opacity_materials: Vec<(usize, Entity, Handle<MenuMaterial>)>,
    particles: Option<particles::ParticleScene>,
    lighting: Option<crate::menu_lighting::Lighting>,
    camera_pose: Option<pcx_gfx::mdx_billboard::CameraPosePlan>,
    camera_animation: Option<(Entity, pcx_gfx::mdx_camera::CameraPlan)>,
    clip: Option<pcx_gfx::mdx_particles::Clip>,
    /// The clip's first frame.
    interval_start: u32,
    /// The clip's length in milliseconds.
    duration_ms: u32,
    /// Position within the clip.
    time_ms: f32,
    /// Monotonic elapsed time, which is what global sequences run on.
    elapsed: std::time::Duration,
    /// `GLBS` durations, indexed by global-sequence id.
    global_durations: Vec<u32>,
    following: Option<ScenePhase>,
    clip_origin_ms: u64,
    created_at: Option<Instant>,
    /// Owned here so a replaced scene starts without the last one's rig and pose.
    scratch: MainMenuScratch,
}

impl MainMenuScene {
    #[cfg(all(test, feature = "test-fixtures", not(target_arch = "wasm32")))]
    pub(crate) fn capture_clock(&self) -> Option<serde_json::Value> {
        self.model.as_ref()?;
        Some(serde_json::json!({
            "global_elapsed": self.elapsed,
            "clip_origin_ms": self.clip_origin_ms,
            "interval_start_ms": self.interval_start,
            "local_ms": self.time_ms,
        }))
    }

    fn presentation_delta(
        &mut self,
        time: &Time<Real>,
        strategy: Option<&bevy::time::TimeUpdateStrategy>,
    ) -> std::time::Duration {
        // A manual timeline has no wall-clock import interval to subtract.
        if !matches!(
            strategy,
            None | Some(bevy::time::TimeUpdateStrategy::Automatic)
        ) {
            self.created_at = None;
            return time.delta();
        }
        match (self.created_at, time.last_update()) {
            (Some(created), Some(frame)) if frame <= created => std::time::Duration::ZERO,
            (Some(created), Some(frame)) => {
                self.created_at = None;
                // Import work before publication belongs to neither animation phase.
                frame.duration_since(created).min(time.delta())
            }
            _ => {
                self.created_at = None;
                time.delta()
            }
        }
    }
}

/// A campaign backdrop plays its authored entrance once before its idle sequence.
#[derive(Clone, Copy)]
pub enum Entrance {
    Idle,
    Birth,
}

struct ScenePhase {
    clip: Option<pcx_gfx::mdx_particles::Clip>,
    camera: pcx_gfx::mdx_camera::CameraPlan,
    opacity: pcx_gfx::mdx_opacity::OpacityPlan,
    textures: pcx_gfx::mdx_texture_selection::TextureSelectionPlan,
    uv: pcx_gfx::mdx_uv_translation::UvTranslationPlan,
    lighting: crate::menu_lighting::Lighting,
}

/// Build the background from the model's bytes.
///
/// `textures` must contain every rendered first-layer static/KMTF image. Missing,
/// ambiguous or unsupported dependencies refuse before geosets are spawned.
///
/// The camera and lights come from the model. The camera is given `order: -1`
/// so it draws **before** the UI camera; see the module docs for the caller's
/// UI camera configuration.
pub fn spawn(
    commands: &mut Commands,
    assets: GeosetAssets,
    particle_materials: &mut Assets<ParticleMaterial>,
    source: &str,
    bytes: &[u8],
    textures: &[pcx_gfx::LoadedTexture],
    (fog, lighting_parameters, entrance): (
        crate::menu_fog::MenuFog,
        pcx_play::menu_lighting::Parameters,
        Entrance,
    ),
) -> Result<SceneInfo, SceneError> {
    let GeosetAssets {
        meshes,
        materials,
        images,
    } = assets;
    let m = pcx_mdl::Mdlx::parse(bytes).map_err(|e| SceneError::Decode(e.to_string()))?;
    let cameras = m
        .cameras(bytes)
        .map_err(|e| SceneError::Decode(format!("{source}: CAMS: {e}")))?;
    let cam = cameras.first().ok_or_else(|| {
        SceneError::Decode(format!("{source}: missing authored background camera"))
    })?;
    let projection = MenuCameraProjection::checked(
        cam.field_of_view,
        [crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H],
        cam.near,
        cam.far,
    )
    .map_err(|e| SceneError::Decode(format!("{source}: CAMS {}: {e}", cam.name)))?;
    let model =
        pcx_gfx::load_model(bytes, source).map_err(|e| SceneError::Decode(e.to_string()))?;
    let runtime = pcx_gfx::mdx_runtime::RuntimePlan::parse(bytes)
        .map_err(|e| SceneError::Decode(e.to_string()))?;
    let joints = &runtime.joints;
    let bones = joints.joints().to_vec();
    let pivots = Some(joints.pivots().clone());

    // Each phase is admitted before any entity is published.
    let sequences = m
        .sequences(bytes)
        .map_err(|e| SceneError::Decode(e.to_string()))?;
    let idle = sequences
        .iter()
        .find(|s| s.name == "Stand" && !s.non_looping)
        .or_else(|| sequences.iter().find(|s| s.name == "Stand"))
        .or_else(|| sequences.first());
    let (clip, following_clip) = match entrance {
        Entrance::Idle => (idle, None),
        Entrance::Birth => {
            let mut births = sequences.iter().filter(|sequence| sequence.name == "Birth");
            let birth = births
                .next()
                .ok_or_else(|| SceneError::Decode(format!("{source}: missing Birth")))?;
            let stand = idle
                .filter(|sequence| sequence.name == "Stand")
                .ok_or_else(|| {
                    SceneError::Decode(format!("{source}: missing Stand after Birth"))
                })?;
            if births.next().is_some() || birth.interval_end < birth.interval_start {
                return Err(SceneError::Decode(format!(
                    "{source}: ambiguous or reversed Birth"
                )));
            }
            if birth.interval_start == birth.interval_end {
                (Some(stand), None)
            } else {
                (Some(birth), Some(stand))
            }
        }
    };
    let phase =
        |sequence: Option<&pcx_mdl::Sequence>, birth: bool| -> Result<ScenePhase, SceneError> {
            let interval = sequence.map_or([0, 0], |clip| [clip.interval_start, clip.interval_end]);
            Ok(ScenePhase {
                clip: sequence.map(|clip| pcx_gfx::mdx_particles::Clip {
                    interval,
                    looping: !birth && !clip.non_looping,
                }),
                camera: pcx_gfx::mdx_camera::CameraPlan::checked(
                    cam,
                    interval,
                    &runtime.global_sequences,
                )
                .map_err(|e| SceneError::Decode(format!("{source}: CAMS {}: {e}", cam.name)))?,
                opacity: pcx_gfx::mdx_opacity::OpacityPlan::checked(&runtime, interval)
                    .map_err(|e| SceneError::Decode(format!("{source}: {e}")))?,
                textures: texture_selection(&runtime, interval, source)?,
                uv: pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
                    &runtime, interval, source,
                )?,
                lighting: crate::menu_lighting::Lighting::checked(
                    source,
                    &m,
                    bytes,
                    &runtime,
                    interval,
                    lighting_parameters.clone(),
                )
                .map_err(SceneError::Decode)?,
            })
        };
    let ScenePhase {
        clip: selected_clip,
        camera: camera_animation,
        opacity,
        textures: texture_selection,
        uv: uv_translation,
        mut lighting,
    } = phase(clip, following_clip.is_some())?;
    let mut following = following_clip
        .map(|clip| phase(Some(clip), false))
        .transpose()?;
    let interval = selected_clip.map_or([0, 0], |clip| clip.interval);
    let camera_pose = animated_camera_pose(&camera_animation, interval[0], 0)
        .map_err(|e| SceneError::Decode(format!("{source}: CAMS {}: {e}", cam.name)))?;
    let camera_pose_plan =
        pcx_gfx::mdx_billboard::CameraPosePlan::checked(&runtime.joints, camera_pose.rotation)
            .map_err(|error| SceneError::Decode(format!("{source}: BONE/HELP: {error}")))?;
    if let Some(next) = &following {
        preflight_geosets(
            &GeosetSource {
                m: &m,
                bytes,
                source,
                model: &model,
                textures,
                runtime: &runtime,
                selection: &next.textures,
                uv_translation: &next.uv,
                native_cutout_reference: Some(lighting_parameters.cutout_reference),
                material_layers: None,
                culls_back_faces: false,
            },
            &next.opacity,
            next.clip.map_or(0, |clip| clip.interval[0]),
        )?;
    }
    let particle_admission = particles::prepare(
        source,
        &m,
        bytes,
        &runtime,
        textures,
        selected_clip.map(|clip| (clip, following.as_ref().and_then(|phase| phase.clip))),
        Some(&lighting_parameters),
    )
    .map_err(|error| SceneError::Particles {
        source_name: source.into(),
        error: Box::new(error),
    })?;
    let (particle_prepared, particle_gap) = match particle_admission {
        particles::Admission::Absent => (None, None),
        particles::Admission::Unsupported(error) => {
            warn!("{source}: PRE2 batch unsupported: {error}");
            (None, Some(error.to_string()))
        }
        particles::Admission::Ready(prepared) => (Some(*prepared), None),
    };
    let mut info = SceneInfo {
        bones: joints
            .kinds()
            .iter()
            .filter(|&&kind| kind == pcx_gfx::mdx_runtime::JointKind::Bone)
            .count(),
        helpers: joints
            .kinds()
            .iter()
            .filter(|&&kind| kind == pcx_gfx::mdx_runtime::JointKind::Helper)
            .count(),
        global_sequence_tracks: bones
            .iter()
            .flat_map(|b| b.tracks.iter())
            .filter(|t| t.global_sequence_id >= 0)
            .count(),
        particle_emitters: particle_prepared
            .as_ref()
            .map_or(0, particles::Prepared::count),
        particle_gap,
        sequence: clip.map(|s| s.name.clone()).unwrap_or_default(),
        duration_ms: clip.map(|s| s.duration()).unwrap_or(0),
        ..default()
    };

    let Geosets {
        handles,
        bound: opacity_materials,
        textures: mut texture_bindings,
    } = spawn_geosets(
        commands,
        GeosetAssets {
            meshes,
            materials,
            images,
        },
        GeosetSource {
            m: &m,
            bytes,
            source,
            model: &model,
            textures,
            runtime: &runtime,
            selection: &texture_selection,
            uv_translation: &uv_translation,
            native_cutout_reference: Some(lighting_parameters.cutout_reference),
            material_layers: None,
            culls_back_faces: false,
        },
        &opacity,
        interval[0],
        &mut info,
        MainMenuSceneEntity,
    )?;

    // The model's camera zero, with source clips and logical projection.
    info.cameras = cameras.len();
    let camera = commands
        .spawn((
            Camera3d::default(),
            crate::menu_composition::MenuColourCamera,
            // Preserve source-art colors instead of adding Bevy's filmic transform.
            Tonemapping::None,
            DebandDither::Disabled,
            Projection::custom(projection),
            camera_pose,
            fog.distance_fog(),
            Camera {
                order: -1,
                clear_color: ClearColorConfig::Custom(Color::srgb(0.0, 0.0, 0.0)),
                ..default()
            },
            MainMenuSceneCamera,
            MainMenuSceneEntity,
        ))
        .id();

    let particles = particle_prepared.map(|prepared| {
        let (particles, order) = prepared.spawn(
            commands,
            particles::ParticleAssets {
                meshes,
                materials: particle_materials,
                images,
            },
            &mut texture_bindings,
            camera,
            &opacity_materials,
            &runtime,
        );
        commands.entity(camera).insert(order);
        particles
    });

    info.lights = lighting.count();
    lighting.bind(&opacity_materials, materials);
    if let Some(next) = &mut following {
        next.lighting.bind(&opacity_materials, materials);
    }
    let skeleton = skin_geosets(
        Rig {
            blend: None,
            interval,
            model: &model,
            bones: &bones,
            pivots: pivots.as_ref().unwrap(),
            global_durations: &runtime.global_sequences,
            look_at: None,
            hidden: &[],
            camera_pose: Some(&camera_pose_plan),
        },
        &handles,
        interval[0],
        0,
        meshes,
    )
    .map_err(|error| SceneError::Decode(format!("{source}: BONE/HELP: {error}")))?;
    lighting
        .apply(
            &model,
            &skeleton,
            (&handles, &opacity_materials),
            (interval[0], 0),
            (meshes, materials),
        )
        .map_err(SceneError::Decode)?;

    commands.insert_resource(MainMenuScene {
        model: Some(model),
        particles,
        lighting: Some(lighting),
        camera_pose: Some(camera_pose_plan),
        camera_animation: Some((camera, camera_animation)),
        clip: selected_clip,
        bones,
        pivots,
        handles,
        opacity: Some(opacity),
        opacity_materials,
        texture_selection: Some(texture_selection),
        texture_bindings,
        uv_translation: Some(uv_translation),
        interval_start: clip.map(|s| s.interval_start).unwrap_or(0),
        duration_ms: clip.map(|s| s.duration()).unwrap_or(0),
        time_ms: 0.0,
        elapsed: std::time::Duration::ZERO,
        global_durations: runtime.global_sequences,
        following,
        clip_origin_ms: 0,
        created_at: Some(Instant::now()),
        scratch: default(),
    });
    info!(bones = info.bones, helpers = info.helpers, sequence = %info.sequence, global_sequence_tracks = info.global_sequence_tracks, "Original menu animation source");
    Ok(info)
}

/// The asset stores a model's geosets are added to.
pub struct GeosetAssets<'a> {
    pub meshes: &'a mut Assets<Mesh>,
    pub materials: &'a mut Assets<MenuMaterial>,
    pub images: &'a mut Assets<Image>,
}

/// One parsed model and the decoded textures its geosets bind.
pub struct GeosetSource<'a> {
    pub m: &'a pcx_mdl::Mdlx,
    pub bytes: &'a [u8],
    pub source: &'a str,
    pub model: &'a pcx_gfx::LoadedModel,
    pub textures: &'a [pcx_gfx::LoadedTexture],
    pub runtime: &'a pcx_gfx::mdx_runtime::RuntimePlan,
    pub selection: &'a pcx_gfx::mdx_texture_selection::TextureSelectionPlan,
    pub uv_translation: &'a pcx_gfx::mdx_uv_translation::UvTranslationPlan,
    pub native_cutout_reference: Option<f32>,
    /// Projected material index -> authored MTLS material/layer; absent means layer zero.
    pub material_layers: Option<&'a [(usize, usize)]>,
    /// Cull back faces of layers without `TwoSided`, keeping authored index order.
    /// Only `true` for a world transform with a positive determinant. Such a transform
    /// preserves handedness, which keeps the counter-clockwise front on the normal side
    /// of an authored surface. It does not prove that every authored normal agrees with
    /// its winding, and it says nothing about the renderer compensating mirrors. Bevy
    /// corrects only the shader's front facing for negative determinants, not the
    /// rasterizer cull, so mirrored roots are refused by `Actor::spawn`. Scenery, the
    /// menu and sprite callers pass `false`.
    pub culls_back_faces: bool,
}

/// One geoset's authored id, its entity and its material.
pub type BoundGeoset = (usize, Entity, Handle<MenuMaterial>);

/// The meshes [`spawn_geosets`] created, parallel to the model's meshes, and the
/// material each geoset's opacity is written to.
pub struct Geosets {
    pub handles: Vec<Handle<Mesh>>,
    pub bound: Vec<BoundGeoset>,
    pub textures: TextureBindings,
}

/// Read-only admission shared by whole-model batches and the spawn writer.
pub struct GeosetPreflight<'a> {
    required: std::collections::BTreeMap<u32, &'a pcx_gfx::LoadedTexture>,
    initial: Vec<(u32, MenuMaterial, Option<BlendGap>)>,
}

pub fn preflight_geosets<'a>(
    input: &GeosetSource<'a>,
    opacity: &pcx_gfx::mdx_opacity::OpacityPlan,
    frame: u32,
) -> Result<GeosetPreflight<'a>, SceneError> {
    let GeosetSource {
        m,
        bytes,
        source,
        model,
        textures,
        runtime,
        selection,
        uv_translation,
        native_cutout_reference,
        material_layers,
        culls_back_faces,
    } = *input;
    let required = required_texture_images(source, runtime, textures)?;
    let mdl_materials = m
        .materials(bytes)
        .map_err(|e| SceneError::Decode(format!("{source}: {e}")))?;
    if model.meshes.len() != runtime.geosets.len() {
        return Err(SceneError::Decode(format!(
            "{source}: mesh/GEOS count mismatch"
        )));
    }
    // Preflight every initial selection and opacity before any asset/entity write.
    let mut initial = Vec::with_capacity(model.meshes.len());
    for mesh in &model.meshes {
        let fail =
            |reason| texture_failure(source, mesh.geoset, mesh.material_id as usize, None, reason);
        let binding = runtime
            .geosets
            .get(mesh.geoset)
            .ok_or_else(|| fail("mesh has no checked GEOS binding"))?;
        if binding.geoset_id != mesh.geoset || binding.material_id != mesh.material_id as usize {
            return Err(fail("mesh/checked GEOS material mismatch"));
        }
        let layer = runtime
            .materials
            .get(binding.material_id)
            .and_then(|material| material.layers.first())
            .ok_or_else(|| fail("missing checked first material layer for fog"))?;
        let fog_enabled = crate::menu_fog::material_fog_enabled(
            layer.properties.shading_flags,
            layer.properties.filter_mode,
        );
        let id = selection
            .sample(mesh.geoset, frame, 0)
            .ok_or_else(|| fail("missing initial TEXS sample"))?;
        if !required.contains_key(&id) {
            return Err(fail("initial sample has no admitted TEXS image"));
        }
        let alpha = opacity
            .sample(mesh.geoset, frame, 0)
            .ok_or_else(|| fail("missing initial opacity binding"))?;
        let rgb = opacity
            .sample_material_colour(mesh.geoset, frame, 0)
            .map_err(|error| SceneError::Decode(format!("{source}: {error}")))?;
        let base_color = checked_geoset_colour(mesh.geoset, rgb, alpha)
            .map_err(|error| SceneError::Decode(format!("{source}: {error}")))?;
        let uv = sampled_uv_transform(
            uv_translation,
            source,
            mesh.geoset,
            mesh.material_id as usize,
            frame,
            0,
        )?;
        let flags = match material_layers {
            None => layer_flags(&mdl_materials, mesh.material_id as usize),
            Some(source_layers) => {
                let &(material, ordinal) = source_layers
                    .get(binding.material_id)
                    .ok_or_else(|| fail("missing authored layer projection"))?;
                let source = mdl_materials
                    .get(material)
                    .ok_or_else(|| fail("missing authored material"))?
                    .checked_layers()
                    .map_err(|e| SceneError::Decode(e.to_string()))?;
                let source = source
                    .get(ordinal)
                    .ok_or_else(|| fail("missing authored layer"))?;
                let (alpha_mode, blend_gap) = alpha_mode_of(source.properties.filter_mode);
                LayerFlags {
                    unshaded: source.properties.shading_flags & 1 != 0,
                    alpha_mode,
                    alpha: source.properties.static_alpha,
                    blend_gap,
                }
            }
        };
        let mut material = crate::menu_material::checked_source_mode(
            StandardMaterial {
                base_color,
                uv_transform: uv,
                // Preserve the existing scenery roughness convention.
                perceptual_roughness: 1.0,
                unlit: flags.unshaded,
                fog_enabled,
                alpha_mode: flags.alpha_mode,
                cull_mode: back_face_culling(layer.properties.shading_flags, culls_back_faces),
                // Alpha-tested cutout cards (foliage) are open geometry drawn
                // with culling off: without two-sided shading their back faces
                // sample the flipped normal as unlit and render as dark cards
                // with fringed edges. Bevy flips the backface normal for
                // double-sided materials, so both sides of an open card shade
                // from the same authored material. Closed cutout geometry is
                // unaffected (its back faces stay depth-hidden), and front
                // faces shade exactly as before. This is a reconstruction
                // choice for the unproved native two-sided policy.
                double_sided: layer.properties.filter_mode == 1,
                ..default()
            },
            layer.properties.filter_mode,
            layer.properties.shading_flags,
        )
        .map_err(|error| {
            SceneError::Decode(format!(
                "{source}: geoset {} material {}: {error}",
                mesh.geoset, mesh.material_id
            ))
        })?;
        if layer.properties.filter_mode == 1
            && let Some(reference) = native_cutout_reference
        {
            material
                .extension
                .bind_native_cutout(&mut material.base, reference)
                .map_err(|error| {
                    SceneError::Decode(format!(
                        "{source}: geoset {} material {}: {error}",
                        mesh.geoset, mesh.material_id
                    ))
                })?;
        }
        let gap = flags.blend_gap;
        initial.push((id, material, gap));
    }
    Ok(GeosetPreflight { required, initial })
}

/// Spawns one entity per geoset, with the material its own `material_id` and
/// layer flags describe and its opacity at `frame`. `bundle` is added to each.
pub fn spawn_geosets(
    commands: &mut Commands,
    assets: GeosetAssets,
    source: GeosetSource,
    opacity: &pcx_gfx::mdx_opacity::OpacityPlan,
    frame: u32,
    info: &mut SceneInfo,
    bundle: impl Bundle + Clone,
) -> Result<Geosets, SceneError> {
    let GeosetAssets {
        meshes,
        materials,
        images,
    } = assets;
    let GeosetPreflight { required, initial } = preflight_geosets(&source, opacity, frame)?;
    let GeosetSource {
        source,
        model,
        runtime,
        ..
    } = source;
    let mut texture_bindings = cache_texture_images(source, runtime, &required, images);
    let mut handles = Vec::with_capacity(model.meshes.len());
    let mut bound = Vec::with_capacity(model.meshes.len());
    for (mesh, (texture_id, mut material, gap)) in model.meshes.iter().zip(initial) {
        let id = mesh.material_id as usize;
        if let Some(gap) = gap {
            warn!(
                material_id = id,
                reason = gap.reason(),
                "Original menu material rendering gap"
            );
            info.blend_gaps.push(gap);
        }
        material.base.base_color_texture = Some(texture_bindings.images[&texture_id].clone());
        let alpha = material.base.base_color.alpha();
        let mut uploaded_mesh = pcx_gfx::to_bevy_mesh(mesh);
        if !material.base.unlit {
            // Source lighting still writes per-vertex colours on the CPU.
            uploaded_mesh.asset_usage = bevy::asset::RenderAssetUsages::default();
        }
        let material = materials.add(material);
        handles.push(meshes.add(uploaded_mesh));
        let entity = commands
            .spawn((
                Mesh3d(handles.last().unwrap().clone()),
                MeshMaterial3d(material.clone()),
                if alpha <= 0.0 {
                    Visibility::Hidden
                } else {
                    Visibility::Inherited
                },
                bundle.clone(),
            ))
            .id();
        texture_bindings.materials.push(TextureBinding {
            geoset: mesh.geoset,
            material_id: id,
            material: material.clone(),
            last_texture: texture_id,
        });
        bound.push((mesh.geoset, entity, material));
        info.geosets += 1;
    }
    Ok(Geosets {
        handles,
        bound,
        textures: texture_bindings,
    })
}

/// Writes each bound geoset's opacity at `frame`, hiding the ones at zero.
pub fn apply_opacity<F: bevy::ecs::query::QueryFilter>(
    opacity: &pcx_gfx::mdx_opacity::OpacityPlan,
    bound: &[BoundGeoset],
    frame: u32,
    elapsed_ms: u64,
    materials: &mut Assets<MenuMaterial>,
    visibility: &mut Query<&mut Visibility, F>,
) {
    for (geoset, entity, handle) in bound {
        let Some(alpha) = opacity.sample(*geoset, frame, elapsed_ms) else {
            continue;
        };
        // Assigning an unchanged value would still raise an asset-modified event.
        if let Some(material) = materials.get(handle)
            && material.base.base_color.with_alpha(alpha) != material.base.base_color
        {
            let mut material = materials.get_mut(handle).expect("checked material");
            material.base.base_color = material.base.base_color.with_alpha(alpha);
        }
        let wanted = if alpha <= 0.0 {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if let Ok(mut visibility) = visibility.get_mut(*entity)
            && *visibility != wanted
        {
            *visibility = wanted;
        }
    }
}

/// Writes each bound geoset's RGB at `frame`, preserving its composed alpha.
pub fn apply_geoset_colour(
    opacity: &pcx_gfx::mdx_opacity::OpacityPlan,
    bound: &[BoundGeoset],
    frame: u32,
    elapsed_ms: u64,
    materials: &mut Assets<MenuMaterial>,
) -> Result<(), SceneError> {
    for (geoset, _, handle) in bound {
        let rgb = opacity
            .sample_material_colour(*geoset, frame, elapsed_ms)
            .map_err(|error| SceneError::Decode(error.to_string()))?;
        let material = materials.get(handle).ok_or_else(|| {
            SceneError::Decode(format!("geoset {geoset}: missing bound colour material"))
        })?;
        checked_geoset_colour(*geoset, rgb, material.base.base_color.alpha())?;
    }
    // The immutable plan resamples identically after every target has been checked.
    for (geoset, _, handle) in bound {
        let rgb = opacity
            .sample_material_colour(*geoset, frame, elapsed_ms)
            .expect("validated colour sample");
        let current = materials.get(handle).expect("validated colour material");
        let colour = checked_geoset_colour(*geoset, rgb, current.base.base_color.alpha())
            .expect("validated representable colour");
        if current.base.base_color != colour {
            materials
                .get_mut(handle)
                .expect("validated colour material")
                .base
                .base_color = colour;
        }
    }
    Ok(())
}

pub(crate) fn checked_geoset_colour(
    geoset: usize,
    rgb: [f32; 3],
    alpha: f32,
) -> Result<Color, SceneError> {
    let colour = crate::menu_composition::colour([rgb[0], rgb[1], rgb[2], alpha]);
    let linear = colour.to_linear();
    if [linear.red, linear.green, linear.blue, linear.alpha]
        .iter()
        .all(|component| component.is_finite())
    {
        Ok(colour)
    } else {
        Err(SceneError::Decode(format!(
            "geoset {geoset}: colour cannot be represented as finite working RGBA"
        )))
    }
}

/// A model's rest meshes and the joints that pose them.
pub struct Rig<'a> {
    /// Selected authored local sequence; global tracks keep independent clocks.
    pub interval: [u32; 2],
    pub model: &'a pcx_gfx::LoadedModel,
    pub bones: &'a [pcx_mdl::Bone],
    pub pivots: &'a pcx_mdl::Pivots,
    /// `GLBS` durations, indexed by global-sequence id.
    pub global_durations: &'a [u32],
    /// Checked camera basis for this frame; panels retain their independent pose path.
    pub camera_pose: Option<&'a pcx_gfx::mdx_billboard::CameraPosePlan>,
    /// Script-selected bone and target in source model space.
    pub look_at: Option<(&'a str, Vec3)>,
    pub blend: Option<pcx_play::unit_model::BlendSample<'a>>,
    /// Geosets, in model mesh order, that the caller draws nowhere this pose. Their vertices keep
    /// the last pose they were skinned with, which no frame shows; empty means every geoset is
    /// drawn.
    pub hidden: &'a [bool],
}

/// Zero-allocation variant of [`skin_geosets`] using a precompiled rig and caller-owned scratch.
///
/// Leaves the posed bone matrices in `scratch.matrices` so callers can pass them directly
/// to sun lighting or ribbons without allocating a `Skeleton` (or cloning bone names).
pub fn skin_geosets_compiled(
    rig: Rig,
    compiled: &pcx_gfx::CompiledRig,
    scratch: &mut pcx_gfx::SkinScratch,
    handles: &[Handle<Mesh>],
    frame: u32,
    elapsed_ms: u32,
    meshes: &mut Assets<Mesh>,
) -> Result<(), SceneError> {
    scratch.poses.clear();
    scratch.poses.reserve(rig.bones.len());
    for b in rig.bones {
        scratch.poses.push(tracked_pose(
            b,
            frame,
            elapsed_ms,
            rig.global_durations,
            rig.interval,
        ));
    }
    if let Some(blend) = rig.blend {
        if blend.from.len() != scratch.poses.len() {
            return Err(SceneError::Decode("unit blend joint shape differs".into()));
        }
        for ((pose, from), bone) in scratch.poses.iter_mut().zip(blend.from).zip(rig.bones) {
            *pose = pcx_mdl::blend_joint_pose(bone, *from, *pose, blend.weight)
                .map_err(|e| SceneError::Decode(e.into()))?;
        }
    }
    match rig.camera_pose {
        Some(plan) => plan
            .pose_matrices_into(
                &scratch.poses,
                &mut scratch.matrices,
                &mut scratch.rotations,
            )
            .map_err(|error| SceneError::Decode(error.into()))?,
        None => compiled
            .skeleton
            .bone_matrices_into(&scratch.poses, &mut scratch.matrices),
    }
    if let Some((bone, target)) = rig.look_at {
        pcx_gfx::mdx_look_at::apply_matrices(
            &mut scratch.matrices,
            rig.bones,
            rig.pivots,
            bone,
            target,
        )
        .map_err(|error| SceneError::Decode(error.into()))?;
    }
    let geoset_count = rig.model.meshes.len();
    if scratch.last_geoset_groups.len() != geoset_count {
        scratch.last_geoset_groups.clear();
        scratch
            .last_geoset_groups
            .resize_with(geoset_count, Vec::new);
    }
    scratch.geoset_changed.clear();
    scratch.geoset_changed.resize(geoset_count, false);
    for (index, (handle, rest)) in handles.iter().zip(&rig.model.meshes).enumerate() {
        if rest.bone_indices.is_empty() || rig.hidden.get(index) == Some(&true) {
            continue;
        }
        pcx_gfx::group_matrices_compiled(
            &compiled.geosets[index],
            &scratch.matrices,
            &mut scratch.group_matrices,
        );
        let prev = &mut scratch.last_geoset_groups[index];
        let unchanged = prev.len() == scratch.group_matrices.len()
            && !prev.is_empty()
            && prev
                .iter()
                .zip(&scratch.group_matrices)
                .all(|(a, b)| match (a, b) {
                    (None, None) => true,
                    (Some(x), Some(y)) => x.map(f32::to_bits) == y.map(f32::to_bits),
                    _ => false,
                });
        if unchanged {
            continue;
        }
        scratch.geoset_changed[index] = true;
        prev.clear();
        prev.extend_from_slice(&scratch.group_matrices);
        pcx_gfx::skin_mesh_with_groups_into(rest, &scratch.group_matrices, &mut scratch.positions);
        pcx_gfx::set_mesh_positions_slice(meshes, handle, &scratch.positions);
    }
    Ok(())
}

/// Poses the skeleton at `frame` and rewrites every geoset's positions.
///
/// The poses compose through the decoder's own matrix convention
/// ([`pcx_gfx::pose_from_poses`] and [`pcx_gfx::skin_mesh`]); global-sequence
/// tracks run on `elapsed_ms` (see [`tracked_pose`]).
pub fn skin_geosets(
    rig: Rig,
    handles: &[Handle<Mesh>],
    frame: u32,
    elapsed_ms: u32,
    meshes: &mut Assets<Mesh>,
) -> Result<pcx_gfx::Skeleton, SceneError> {
    let mut poses: Vec<pcx_mdl::Pose> = rig
        .bones
        .iter()
        .map(|b| tracked_pose(b, frame, elapsed_ms, rig.global_durations, rig.interval))
        .collect();
    if let Some(blend) = rig.blend {
        if blend.from.len() != poses.len() {
            return Err(SceneError::Decode("unit blend joint shape differs".into()));
        }
        for ((pose, from), bone) in poses.iter_mut().zip(blend.from).zip(rig.bones) {
            *pose = pcx_mdl::blend_joint_pose(bone, *from, *pose, blend.weight)
                .map_err(|e| SceneError::Decode(e.into()))?;
        }
    }
    let mut skeleton = match rig.camera_pose {
        Some(plan) => plan
            .pose(&poses)
            .map_err(|error| SceneError::Decode(error.into()))?,
        None => pcx_gfx::pose_from_poses(rig.model, rig.bones, rig.pivots, &poses),
    };
    if let Some((bone, target)) = rig.look_at {
        pcx_gfx::mdx_look_at::apply(&mut skeleton, rig.bones, rig.pivots, bone, target)
            .map_err(|error| SceneError::Decode(error.into()))?;
    }
    for (index, (handle, rest)) in handles.iter().zip(&rig.model.meshes).enumerate() {
        if rest.bone_indices.is_empty() || rig.hidden.get(index) == Some(&true) {
            continue;
        }
        pcx_gfx::set_mesh_positions(meshes, handle, pcx_gfx::skin_mesh(rest, &skeleton));
    }
    Ok(skeleton)
}

/// Marker for the camera this module owns, so a caller can find and remove it.
#[derive(Component)]
pub struct MainMenuSceneCamera;

/// All entities owned by a scene, so changing expansion removes the old scene.
#[derive(Component, Clone)]
pub struct MainMenuSceneEntity;

/// A material's last selected TEXS record; paths do not identify sampler state.
struct TextureBinding {
    geoset: usize,
    material_id: usize,
    material: Handle<MenuMaterial>,
    last_texture: u32,
}

#[derive(Default)]
pub struct TextureBindings {
    source: String,
    images: std::collections::BTreeMap<u32, Handle<Image>>,
    materials: Vec<TextureBinding>,
}

impl TextureBindings {
    /// Every image this spawn created, so its owner can release them at teardown.
    pub fn image_handles(&self) -> impl Iterator<Item = &Handle<Image>> {
        self.images.values()
    }
}

pub fn texture_selection(
    runtime: &pcx_gfx::mdx_runtime::RuntimePlan,
    interval: [u32; 2],
    source: &str,
) -> Result<pcx_gfx::mdx_texture_selection::TextureSelectionPlan, SceneError> {
    pcx_gfx::mdx_texture_selection::TextureSelectionPlan::checked(runtime, interval).map_err(
        |error| SceneError::TextureSelection {
            source_name: source.into(),
            error,
        },
    )
}

pub fn elapsed_millis(source: &str, elapsed: std::time::Duration) -> Result<u64, SceneError> {
    u64::try_from(elapsed.as_millis()).map_err(|_| SceneError::Clock {
        source_name: source.into(),
    })
}

/// Advance the independent clock only after its full millisecond range is checked.
pub fn advance_elapsed(
    source: &str,
    elapsed: &mut std::time::Duration,
    delta: std::time::Duration,
) -> Result<u64, SceneError> {
    let next = elapsed
        .checked_add(delta)
        .ok_or_else(|| SceneError::Clock {
            source_name: source.into(),
        })?;
    let millis = elapsed_millis(source, next)?;
    *elapsed = next;
    Ok(millis)
}

fn texture_failure(
    source: &str,
    geoset: usize,
    material: usize,
    texture: Option<(u32, &str)>,
    reason: &'static str,
) -> SceneError {
    let mut context = format!("geoset {geoset} material {material} layer 0");
    if let Some((id, path)) = texture {
        context.push_str(&format!(" TEXS {id} {path:?}"));
    }
    SceneError::TextureImage {
        source_name: source.into(),
        context,
        reason,
    }
}

/// Admit every first-layer static/KMTF edge before allocating images or entities.
fn required_texture_images<'a>(
    source: &str,
    runtime: &pcx_gfx::mdx_runtime::RuntimePlan,
    textures: &'a [pcx_gfx::LoadedTexture],
) -> Result<std::collections::BTreeMap<u32, &'a pcx_gfx::LoadedTexture>, SceneError> {
    let normalize = |path: &str| path.replace('\\', "/").to_ascii_lowercase();
    let mut required = std::collections::BTreeMap::new();
    for binding in &runtime.geosets {
        let fail = |texture, reason| {
            texture_failure(
                source,
                binding.geoset_id,
                binding.material_id,
                texture,
                reason,
            )
        };
        let layer = runtime
            .materials
            .get(binding.material_id)
            .and_then(|material| material.layers.first())
            .ok_or_else(|| fail(None, "missing checked first layer"))?;
        let ids = std::iter::once(layer.properties.texture_id).chain(
            layer
                .texture_tracks
                .iter()
                .flat_map(|track| track.keys.iter().map(|&(_, id)| id)),
        );
        for id in ids {
            if required.contains_key(&id) {
                continue;
            }
            let authored = runtime
                .textures
                .get(id as usize)
                .ok_or_else(|| fail(Some((id, "")), "absent TEXS record"))?;
            let fail = |reason| fail(Some((id, authored.path.as_str())), reason);
            // A caller that supplies the pixels of an unnamed texture (a replaceable slot
            // it fills itself) passes them as an image whose source is empty.
            if authored.path.is_empty() && !textures.iter().any(|image| image.source.is_empty()) {
                return Err(fail("empty texture path; no replacement source supplied"));
            }
            if authored.flags & !(pcx_mdl::TEXTURE_WRAP_WIDTH | pcx_mdl::TEXTURE_WRAP_HEIGHT) != 0 {
                return Err(fail("unsupported TEXS sampler flags"));
            }
            let path = normalize(&authored.path);
            let mut found: Option<&pcx_gfx::LoadedTexture> = None;
            for image in textures
                .iter()
                .filter(|image| normalize(&image.source) == path)
            {
                if image.rgba_bytes().is_none() {
                    return Err(fail("invalid decoded RGBA dimensions or length"));
                }
                if found.is_some_and(|previous| {
                    previous.width != image.width
                        || previous.height != image.height
                        || previous.rgba != image.rgba
                        || previous.mipmaps != image.mipmaps
                }) {
                    return Err(fail("unequal decoded images for canonical path"));
                }
                found = Some(image);
            }
            required.insert(
                id,
                found.ok_or_else(|| fail("missing decoded canonical image"))?,
            );
        }
    }
    Ok(required)
}

/// Admission proved equal canonical pixels; share backing only for equal sampler flags.
fn cache_texture_images(
    source: &str,
    runtime: &pcx_gfx::mdx_runtime::RuntimePlan,
    required: &std::collections::BTreeMap<u32, &pcx_gfx::LoadedTexture>,
    images: &mut Assets<Image>,
) -> TextureBindings {
    let mut shared = std::collections::BTreeMap::new();
    TextureBindings {
        source: source.into(),
        images: required
            .iter()
            .map(|(&id, texture)| {
                let authored = &runtime.textures[id as usize];
                let key = (
                    authored.path.replace('\\', "/").to_ascii_lowercase(),
                    authored.flags,
                );
                let handle = shared.entry(key).or_insert_with(|| {
                    let mut image = crate::menu_composition::image(texture);
                    image.sampler = pcx_gfx::viewer::sampler_for_texture_flags(authored.flags);
                    images.add(image)
                });
                (id, handle.clone())
            })
            .collect(),
        materials: Vec::new(),
    }
}

/// Validate all targets before any write; unchanged selections do not dirty assets.
pub fn apply_texture_selection(
    selection: &pcx_gfx::mdx_texture_selection::TextureSelectionPlan,
    bindings: &mut TextureBindings,
    frame: u32,
    elapsed_ms: u64,
    materials: &mut Assets<MenuMaterial>,
) -> Result<(), SceneError> {
    let mut changes = Vec::new();
    for (index, binding) in bindings.materials.iter().enumerate() {
        let fail = |texture, reason| {
            texture_failure(
                &bindings.source,
                binding.geoset,
                binding.material_id,
                texture,
                reason,
            )
        };
        let id = selection
            .sample(binding.geoset, frame, elapsed_ms)
            .ok_or_else(|| fail(None, "missing sampled TEXS binding"))?;
        let image = bindings
            .images
            .get(&id)
            .ok_or_else(|| fail(Some((id, "")), "missing cached TEXS image"))?;
        if materials.get(&binding.material).is_none() {
            return Err(fail(Some((id, "")), "missing bound material"));
        }
        if id != binding.last_texture {
            changes.push((index, id, image.clone()));
        }
    }
    for (index, id, image) in changes {
        let binding = &mut bindings.materials[index];
        // Every target was validated above; exclusive Assets access prevents removal.
        // Distinct authored TEXS IDs may share the same backing image.
        if materials
            .get(&binding.material)
            .expect("validated texture material")
            .base
            .base_color_texture
            .as_ref()
            != Some(&image)
        {
            materials
                .get_mut(&binding.material)
                .expect("validated texture material")
                .base
                .base_color_texture = Some(image);
        }
        binding.last_texture = id;
    }
    Ok(())
}

/// Convert a checked sample to an absolute transform of the authored UVs.
fn sampled_uv_transform(
    plan: &pcx_gfx::mdx_uv_translation::UvTranslationPlan,
    source: &str,
    geoset: usize,
    material: usize,
    frame: u32,
    elapsed_ms: u64,
) -> Result<bevy::math::Affine2, SceneError> {
    let sample = plan.sample(geoset, frame, elapsed_ms)?.ok_or_else(|| {
        pcx_gfx::mdx_uv_translation::Error {
            context: format!("{source} geoset {geoset} material {material} layer 0"),
            reason: "missing UV translation sample".into(),
        }
    })?;
    Ok(bevy::math::Affine2::from_translation(Vec2::from_array(
        sample.offset,
    )))
}

/// Validate every target before writing; resampling avoids a per-frame change list.
pub fn apply_uv_translation(
    plan: &pcx_gfx::mdx_uv_translation::UvTranslationPlan,
    bindings: &TextureBindings,
    frame: u32,
    elapsed_ms: u64,
    materials: &mut Assets<MenuMaterial>,
) -> Result<(), SceneError> {
    for binding in &bindings.materials {
        sampled_uv_transform(
            plan,
            &bindings.source,
            binding.geoset,
            binding.material_id,
            frame,
            elapsed_ms,
        )?;
        if materials.get(&binding.material).is_none() {
            return Err(pcx_gfx::mdx_uv_translation::Error {
                context: format!(
                    "{} geoset {} material {} layer 0",
                    bindings.source, binding.geoset, binding.material_id
                ),
                reason: "missing bound UV material".into(),
            }
            .into());
        }
    }
    for binding in &bindings.materials {
        let transform = sampled_uv_transform(
            plan,
            &bindings.source,
            binding.geoset,
            binding.material_id,
            frame,
            elapsed_ms,
        )
        .expect("validated UV sample");
        // Exclusive asset access and pure sampling preserve the validation above.
        if materials
            .get(&binding.material)
            .expect("validated UV material")
            .base
            .uv_transform
            != transform
        {
            materials
                .get_mut(&binding.material)
                .expect("validated UV material")
                .base
                .uv_transform = transform;
        }
    }
    Ok(())
}

/// One bone's pose with global-sequence tracks sampled on their **own** clock.
///
/// A global sequence does not follow the model's `Stand` clip; it runs on its
/// own timeline and continues across clip wraps.
///
/// A bone whose tracks are all local still goes straight to the crate's sampler,
/// so nothing about the ordinary path changes. A bone with any global track has
/// each track sampled at its own time; the time is the **elapsed** clock modulo
/// that sequence's duration, not the clip clock, because a global sequence keeps
/// running across a clip wrap.
///
/// The crate's own interpolation is reused rather than reimplemented: each track
/// is sampled through the borrowed `sample_bone_track`, so Hermite and Bézier
/// easing are still the decoder's without copying owned track bytes.
#[must_use]
pub fn tracked_pose(
    bone: &pcx_mdl::Bone,
    sequence_frame: u32,
    elapsed_ms: u32,
    durations: &[u32],
    interval: [u32; 2],
) -> pcx_mdl::Pose {
    pcx_mdl::sample_joint_pose(bone, sequence_frame, elapsed_ms, durations, interval)
}

/// Buffers and pose state [`advance`] keeps between frames.
#[derive(Default)]
pub struct MainMenuScratch {
    compiled_rig: Option<pcx_gfx::CompiledRig>,
    skin_scratch: pcx_gfx::SkinScratch,
    colours: Vec<[f32; 4]>,
    normal_groups: Vec<Option<Mat3>>,
    hidden: Vec<bool>,
    posed: bool,
}

/// Advances the background's clip and re-skins every geoset.
///
/// This is the whole animation path: the model's `Stand` tracks are sampled at
/// the clip clock, the poses compose into a skeleton through the decoder's own
/// matrix convention, and each geoset's positions are rewritten. It is the same
/// composition `pcx-gfx`'s viewer uses — [`pcx_gfx::pose_from_poses`] and
/// [`pcx_gfx::skin_mesh`] — driven by a clock this module owns rather than by
/// The entrance retires into the admitted idle plans without resetting global time.
#[allow(clippy::too_many_arguments)]
pub fn advance(
    (time, strategy): (Res<Time<Real>>, Option<Res<bevy::time::TimeUpdateStrategy>>),
    mut scene: ResMut<MainMenuScene>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<MenuMaterial>>,
    particle_materials: Res<Assets<ParticleMaterial>>,
    mut visibility: Query<&mut Visibility, With<MainMenuSceneEntity>>,
    mut cameras: Query<&mut Transform, With<MainMenuSceneCamera>>,
) {
    if scene.model.is_none() {
        return;
    }
    let delta = scene.presentation_delta(&time, strategy.as_deref());
    let elapsed_result = {
        let MainMenuScene {
            elapsed,
            texture_bindings,
            ..
        } = &mut *scene;
        advance_elapsed(&texture_bindings.source, elapsed, delta)
    };
    let elapsed_ms = match elapsed_result {
        Ok(elapsed) => elapsed,
        Err(error) => {
            error!("{error}");
            return;
        }
    };
    if scene.following.is_some()
        && elapsed_ms >= scene.clip_origin_ms + u64::from(scene.duration_ms)
    {
        let next = scene.following.take().expect("checked following phase");
        scene.clip_origin_ms += u64::from(scene.duration_ms);
        scene.clip = next.clip;
        scene.interval_start = next.clip.map_or(0, |clip| clip.interval[0]);
        scene.duration_ms = next
            .clip
            .map_or(0, |clip| clip.interval[1] - clip.interval[0]);
        scene.opacity = Some(next.opacity);
        scene.texture_selection = Some(next.textures);
        scene.uv_translation = Some(next.uv);
        scene.lighting = Some(next.lighting);
        if let Some((_, camera)) = &mut scene.camera_animation {
            *camera = next.camera;
        }
        info!(source=%scene.texture_bindings.source, "Original menu backdrop: Birth completed; Stand retains global clock");
    }
    let clip_elapsed_ms = elapsed_ms.saturating_sub(scene.clip_origin_ms);
    let looping = scene.clip.is_none_or(|clip| clip.looping);
    let local_ms = if scene.duration_ms == 0 {
        0
    } else if looping {
        clip_elapsed_ms % u64::from(scene.duration_ms)
    } else {
        clip_elapsed_ms.min(u64::from(scene.duration_ms))
    };
    scene.time_ms = local_ms as f32;
    let frame = scene.interval_start + local_ms as u32;
    let elapsed = scene.elapsed;
    let next_camera = scene
        .camera_animation
        .as_ref()
        .map(|(entity, plan)| {
            animated_camera_pose(plan, frame, elapsed_ms).map(|pose| (*entity, pose))
        })
        .transpose();
    let next_camera = match next_camera {
        Ok(camera) => camera,
        Err(error) => {
            error!("{}: CAMS: {error}", scene.texture_bindings.source);
            return;
        }
    };
    if let Some((entity, pose)) = next_camera {
        let Ok(mut camera) = cameras.get_mut(entity) else {
            error!(
                "{}: CAMS entity ownership was lost",
                scene.texture_bindings.source
            );
            return;
        };
        if let Some(billboards) = scene.camera_pose.as_mut()
            && let Err(error) = billboards.set_camera(pose.rotation)
        {
            error!("{}: CAMS: {error}", scene.texture_bindings.source);
            return;
        }
        // Writing an unchanged pose still marks `Transform` changed and
        // re-extracts the camera every frame.
        if *camera != pose {
            *camera = pose;
        }
    }
    if let Some(particles) = scene.particles.as_mut()
        && particles.enabled()
    {
        let result = cameras
            .get(particles.camera())
            .map_err(|_| particles::Error::Invalid("source camera ownership was lost"))
            .and_then(|camera| {
                particles.advance(
                    delta,
                    elapsed,
                    (camera, camera.rotation * Vec3::Z),
                    &mut meshes,
                    &particle_materials,
                    |entity| visibility.contains(entity),
                )
            });
        match result {
            Ok(changes) => {
                for (entity, visible) in changes {
                    let wanted = if visible {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    };
                    if let Ok(mut state) = visibility.get_mut(entity)
                        && *state != wanted
                    {
                        *state = wanted;
                    }
                }
            }
            Err(error) => {
                error!("{}: PRE2 disabled: {error}", particles.source());
                for entity in particles.disable() {
                    if let Ok(mut state) = visibility.get_mut(entity)
                        && *state != Visibility::Hidden
                    {
                        *state = Visibility::Hidden;
                    }
                }
            }
        }
    }
    if let Some(uv) = &scene.uv_translation
        && let Err(error) = apply_uv_translation(
            uv,
            &scene.texture_bindings,
            frame,
            elapsed_ms,
            &mut materials,
        )
    {
        error!("{error}");
        return;
    }
    {
        let MainMenuScene {
            texture_selection,
            texture_bindings,
            ..
        } = &mut *scene;
        if let Some(selection) = texture_selection
            && let Err(error) = apply_texture_selection(
                selection,
                texture_bindings,
                frame,
                elapsed_ms,
                &mut materials,
            )
        {
            error!("{error}");
            return;
        }
    }
    if let Some(opacity) = &scene.opacity {
        if let Err(error) = apply_geoset_colour(
            opacity,
            &scene.opacity_materials,
            frame,
            elapsed_ms,
            &mut materials,
        ) {
            error!("{error}");
            return;
        }
        apply_opacity(
            opacity,
            &scene.opacity_materials,
            frame,
            elapsed_ms,
            &mut materials,
            &mut visibility,
        );
    }
    let scene = &mut *scene;
    let (Some(model), Some(pivots)) = (scene.model.as_ref(), scene.pivots.as_ref()) else {
        return;
    };
    let MainMenuScratch {
        compiled_rig,
        skin_scratch,
        colours,
        normal_groups,
        hidden,
        posed,
    } = &mut scene.scratch;
    hidden.clear();
    if scene.opacity.is_some() {
        hidden.reserve(scene.opacity_materials.len());
        for (_, entity, _) in &scene.opacity_materials {
            let is_hidden = visibility
                .get(*entity)
                .is_ok_and(|vis| *vis == Visibility::Hidden);
            hidden.push(is_hidden);
        }
    }
    let skippable: &[bool] = if *posed && !hidden.is_empty() {
        hidden.as_slice()
    } else {
        &[]
    };
    let compiled_rig = &*compiled_rig
        .get_or_insert_with(|| pcx_gfx::CompiledRig::new(model, &scene.bones, pivots));
    if let Err(error) = skin_geosets_compiled(
        Rig {
            blend: None,
            interval: scene.clip.map_or([0, 0], |clip| clip.interval),
            model,
            bones: &scene.bones,
            pivots,
            global_durations: &scene.global_durations,
            camera_pose: scene.camera_pose.as_ref(),
            look_at: None,
            hidden: skippable,
        },
        compiled_rig,
        skin_scratch,
        &scene.handles,
        frame,
        elapsed_ms as u32,
        &mut meshes,
    ) {
        error!("{}: {error}", scene.texture_bindings.source);
        return;
    }
    if let Some(lighting) = &scene.lighting
        && let Err(error) = lighting.apply_compiled(
            model,
            compiled_rig,
            &skin_scratch.matrices,
            (&scene.handles, &scene.opacity_materials),
            (frame, elapsed_ms),
            crate::menu_lighting::CompiledLightOut {
                meshes: &mut meshes,
                materials: &mut materials,
                colours,
                normal_groups,
            },
        )
    {
        error!("{error}");
    }
    *posed = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_blending_reaches_the_actual_skinned_mesh_before_hierarchy_composition() {
        let bone = pcx_mdl::Bone {
            offset: 0,
            span: 104,
            name: "joint".into(),
            object_id: 0,
            parent_id: -1,
            flags: 0x100,
            tracks: vec![],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        let rest = pcx_gfx::LoadedMesh {
            positions: vec![[2., 0., 0.]],
            normals: vec![[0., 0., 1.]],
            tex_coords: vec![[0.; 2]],
            indices: vec![],
            vertex_groups: vec![0],
            bone_indices: vec![0],
            group_counts: vec![1],
            geoset: 0,
            material_id: 0,
        };
        let mut meshes = Assets::<Mesh>::default();
        let handle = meshes.add(pcx_gfx::to_bevy_mesh(&rest));
        let model = pcx_gfx::LoadedModel {
            name: "synthetic".into(),
            minimum_extent: [0.; 3],
            maximum_extent: [0.; 3],
            meshes: vec![rest],
            bone_names: vec![bone.name.clone()],
            bone_parents: vec![-1],
            sequences: vec![],
        };
        let from = [pcx_mdl::Pose {
            translation: [8., 0., 0.],
            scale: [3.; 3],
            rotation: [0., 0., 1., 0.],
        }];
        let pivots = pcx_mdl::Pivots(vec![[1., 0., 0.]]);
        let bones = [bone];
        let rig = |weight| Rig {
            interval: [0, 100],
            model: &model,
            bones: &bones,
            pivots: &pivots,
            global_durations: &[],
            camera_pose: None,
            look_at: None,
            hidden: &[],
            blend: Some(pcx_play::unit_model::BlendSample {
                from: &from,
                weight,
            }),
        };
        skin_geosets(rig(0.5), std::slice::from_ref(&handle), 50, 50, &mut meshes).unwrap();
        let positions = match meshes
            .get(&handle)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
        {
            bevy::mesh::VertexAttributeValues::Float32x3(p) => p,
            _ => panic!("positions"),
        };
        // Half turn and scale occur about the pivot, then the blended translation is applied.
        assert!(Vec3::from_array(positions[0]).abs_diff_eq(Vec3::new(5., 2., 0.), 1e-5));
        skin_geosets(rig(1.), std::slice::from_ref(&handle), 50, 50, &mut meshes).unwrap();
        let positions = match meshes
            .get(&handle)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
        {
            bevy::mesh::VertexAttributeValues::Float32x3(p) => p,
            _ => panic!("positions"),
        };
        assert_eq!(positions[0], [2., 0., 0.]);
    }

    #[test]
    fn hidden_geosets_keep_their_last_pose_while_drawn_ones_move() {
        let bone = pcx_mdl::Bone {
            offset: 0,
            span: 104,
            name: "joint".into(),
            object_id: 0,
            parent_id: -1,
            flags: 0x100,
            tracks: vec![],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        let rest = |geoset| pcx_gfx::LoadedMesh {
            positions: vec![[2., 0., 0.]],
            normals: vec![[0., 0., 1.]],
            tex_coords: vec![[0.; 2]],
            indices: vec![],
            vertex_groups: vec![0],
            bone_indices: vec![0],
            group_counts: vec![1],
            geoset,
            material_id: 0,
        };
        let mut meshes = Assets::<Mesh>::default();
        let handles: Vec<_> = (0..2)
            .map(|geoset| meshes.add(pcx_gfx::to_bevy_mesh(&rest(geoset))))
            .collect();
        let model = pcx_gfx::LoadedModel {
            name: "synthetic".into(),
            minimum_extent: [0.; 3],
            maximum_extent: [0.; 3],
            meshes: vec![rest(0), rest(1)],
            bone_names: vec![bone.name.clone()],
            bone_parents: vec![-1],
            sequences: vec![],
        };
        let from = [pcx_mdl::Pose {
            translation: [8., 0., 0.],
            scale: [3.; 3],
            rotation: [0., 0., 1., 0.],
        }];
        let pivots = pcx_mdl::Pivots(vec![[1., 0., 0.]]);
        let bones = [bone];
        let skin = |hidden: &[bool], meshes: &mut Assets<Mesh>| {
            skin_geosets(
                Rig {
                    interval: [0, 100],
                    model: &model,
                    bones: &bones,
                    pivots: &pivots,
                    global_durations: &[],
                    camera_pose: None,
                    look_at: None,
                    hidden,
                    blend: Some(pcx_play::unit_model::BlendSample {
                        from: &from,
                        weight: 0.5,
                    }),
                },
                &handles,
                50,
                50,
                meshes,
            )
            .unwrap();
        };
        let first = |meshes: &Assets<Mesh>, handle: &Handle<Mesh>| match meshes
            .get(handle)
            .unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .unwrap()
        {
            bevy::mesh::VertexAttributeValues::Float32x3(p) => p[0],
            _ => panic!("positions"),
        };
        skin(&[false, true], &mut meshes);
        assert!(
            Vec3::from_array(first(&meshes, &handles[0])).abs_diff_eq(Vec3::new(5., 2., 0.), 1e-5)
        );
        assert_eq!(first(&meshes, &handles[1]), [2., 0., 0.]);
        skin(&[], &mut meshes);
        assert!(
            Vec3::from_array(first(&meshes, &handles[1])).abs_diff_eq(Vec3::new(5., 2., 0.), 1e-5)
        );
    }

    #[test]
    fn presentation_clock_does_not_charge_import_time_to_the_first_pose() {
        let origin = Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut time = Time::<Real>::new(origin);
        time.update_with_instant(origin);
        let mut scene = MainMenuScene {
            created_at: Some(origin + ms(83)),
            ..default()
        };
        assert_eq!(scene.presentation_delta(&time, None), ms(0));
        assert!(scene.created_at.is_some());
        time.update_with_instant(origin + ms(100));
        assert_eq!(scene.presentation_delta(&time, None), ms(17));
        assert!(scene.created_at.is_none());
        time.update_with_instant(origin + ms(129));
        assert_eq!(scene.presentation_delta(&time, None), ms(29));
        scene.created_at = Some(origin + ms(500));
        let strategy = bevy::time::TimeUpdateStrategy::ManualDuration(ms(29));
        assert_eq!(scene.presentation_delta(&time, Some(&strategy)), ms(29));
        assert!(scene.created_at.is_none());
        let mut manual = Time::<Real>::default();
        manual.advance_by(ms(37));
        scene.created_at = Some(origin);
        assert_eq!(scene.presentation_delta(&manual, None), ms(37));
    }

    #[test]
    fn authored_camera_and_billboards_advance_together_on_the_scene_clock() {
        use bevy::ecs::system::RunSystemOnce;
        let track = |magic, width, values: [&[f32]; 2]| pcx_mdl::KeyTrack {
            magic,
            count: 2,
            interpolation: pcx_mdl::Interpolation::Linear,
            global_seq_id: pcx_mdl::NO_ID,
            width,
            stride: 4 + 4 * width,
            raw: [20u32, 60]
                .into_iter()
                .zip(values)
                .flat_map(|(frame, values)| {
                    frame
                        .to_le_bytes()
                        .into_iter()
                        .chain(values.iter().flat_map(|value| value.to_le_bytes()))
                })
                .collect(),
        };
        let input = pcx_mdl::Camera {
            offset: 0,
            size: 120,
            name: "synthetic camera".into(),
            eye: [7., 4., 9.],
            target: [1., 0., 0.],
            field_of_view: 0.7,
            near: 1.,
            far: 97.,
            tracks: vec![
                track(*b"KCTR", 3, [&[2., 0., 0.], &[6., 0., 0.]]),
                track(*b"KTTR", 3, [&[0., 1., 0.], &[0., 3., 0.]]),
                track(*b"KCRL", 1, [&[0.1], &[0.3]]),
            ],
        };
        let bone = pcx_mdl::Bone {
            offset: 0,
            span: 104,
            name: "synthetic billboard".into(),
            object_id: 0,
            parent_id: -1,
            flags: 0x8,
            tracks: vec![],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        let pivots = pcx_mdl::Pivots(vec![[0.; 3]]);
        let joints =
            pcx_gfx::mdx_runtime::JointPlan::checked(std::slice::from_ref(&bone), &[], &pivots)
                .unwrap();
        let mut world = World::new();
        let camera = world
            .spawn((MainMenuSceneCamera, Transform::default()))
            .id();
        let unrelated = Transform::from_xyz(91., 83., 71.);
        let other = world.spawn((MainMenuSceneCamera, unrelated)).id();
        world.init_resource::<Assets<MenuMaterial>>();
        world.init_resource::<Assets<ParticleMaterial>>();
        world.init_resource::<Assets<Mesh>>();
        let mut time = Time::<Real>::default();
        time.advance_by(std::time::Duration::from_millis(20));
        world.insert_resource(time);
        world.insert_resource(MainMenuScene {
            model: Some(pcx_gfx::LoadedModel {
                name: String::new(),
                minimum_extent: [0.; 3],
                maximum_extent: [0.; 3],
                meshes: vec![],
                bone_names: vec![bone.name.clone()],
                bone_parents: vec![-1],
                sequences: vec![],
            }),
            camera_animation: Some((
                camera,
                pcx_gfx::mdx_camera::CameraPlan::checked(&input, [20, 60], &[]).unwrap(),
            )),
            camera_pose: Some(
                pcx_gfx::mdx_billboard::CameraPosePlan::checked(&joints, Quat::IDENTITY).unwrap(),
            ),
            bones: vec![bone],
            pivots: Some(pivots),
            interval_start: 20,
            duration_ms: 40,
            clip: Some(pcx_gfx::mdx_particles::Clip {
                interval: [20, 60],
                looping: true,
            }),
            ..default()
        });
        world.run_system_once(advance).unwrap();
        let actual = world.get::<Transform>(camera).unwrap();
        assert!(actual.translation.abs_diff_eq(Vec3::new(11., 4., 9.), 1e-6));
        let mut expected =
            Transform::from_xyz(11., 4., 9.).looking_at(Vec3::new(1., 2., 0.), Vec3::Z);
        expected.rotation *= Quat::from_rotation_z(0.2);
        assert!(actual.rotation.abs_diff_eq(expected.rotation, 1e-6));
        assert_eq!(*world.get::<Transform>(other).unwrap(), unrelated);
        let skeleton = world
            .resource::<MainMenuScene>()
            .camera_pose
            .as_ref()
            .unwrap()
            .pose(&[pcx_mdl::Pose::default()])
            .unwrap();
        assert!(
            Mat4::from_cols_array(&skeleton.matrices[0])
                .transform_vector3(Vec3::X)
                .abs_diff_eq(expected.rotation * Vec3::Z, 1e-6)
        );
    }

    #[test]
    fn a_replaced_scene_is_posed_with_its_own_rig() {
        let bone = pcx_mdl::Bone {
            offset: 0,
            span: 104,
            name: "joint".into(),
            object_id: 0,
            parent_id: -1,
            flags: 0,
            tracks: vec![pcx_mdl::BoneTrack {
                kind: pcx_mdl::TrackKind::Scaling,
                count: 1,
                interpolation: pcx_mdl::Interpolation::None,
                global_sequence_id: -1,
                offset: 0,
                stride: 16,
                raw: [0u32.to_le_bytes(); 1]
                    .into_iter()
                    .chain([3f32.to_le_bytes(); 3])
                    .flatten()
                    .collect(),
            }],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        let rest = pcx_gfx::LoadedMesh {
            positions: vec![[2., 0., 0.]],
            normals: vec![[0., 0., 1.]],
            tex_coords: vec![[0.; 2]],
            indices: vec![],
            vertex_groups: vec![0],
            bone_indices: vec![0],
            group_counts: vec![1],
            geoset: 0,
            material_id: 0,
        };
        let mut world = World::new();
        world.init_resource::<Assets<MenuMaterial>>();
        world.init_resource::<Assets<ParticleMaterial>>();
        world.init_resource::<Assets<Mesh>>();
        world.init_resource::<Time<Real>>();
        let handles: Vec<_> = (0..2)
            .map(|_| {
                world
                    .resource_mut::<Assets<Mesh>>()
                    .add(pcx_gfx::to_bevy_mesh(&rest))
            })
            .collect();
        let advance = world.register_system(advance);
        let mut model = Some(pcx_gfx::LoadedModel {
            name: "synthetic".into(),
            minimum_extent: [0.; 3],
            maximum_extent: [0.; 3],
            meshes: vec![rest],
            bone_names: vec![bone.name.clone()],
            bone_parents: vec![-1],
            sequences: vec![],
        });
        let mut bones = vec![bone];
        // The second scene reuses the first one's allocations, as the allocator may.
        for (handle, pivot, expected) in [(&handles[0], 0., 6.), (&handles[1], 1., 4.)] {
            world.insert_resource(MainMenuScene {
                model: model.take(),
                bones: std::mem::take(&mut bones),
                pivots: Some(pcx_mdl::Pivots(vec![[pivot, 0., 0.]])),
                handles: vec![handle.clone()],
                ..default()
            });
            world.run_system(advance).unwrap();
            let positions = world
                .resource::<Assets<Mesh>>()
                .get(handle)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_POSITION)
                .and_then(|values| values.as_float3())
                .unwrap()
                .to_vec();
            assert_eq!(positions, vec![[expected, 0., 0.]]);
            let mut scene = world.remove_resource::<MainMenuScene>().unwrap();
            model = scene.model.take();
            bones = std::mem::take(&mut scene.bones);
        }
    }

    #[test]
    fn alpha_update_follows_geoset_id_and_hides_zero_opacity_without_touching_other_materials() {
        use bevy::ecs::system::RunSystemOnce;
        use pcx_gfx::mdx_runtime::{GeosetInput, RuntimeInput, RuntimePlan};
        let mut data = Vec::new();
        for word in [
            0u32,
            0,
            u32::from_le_bytes(*b"LAYS"),
            1,
            28,
            2,
            0,
            0,
            pcx_mdl::NO_ID,
            0,
            1f32.to_bits(),
        ] {
            data.extend(word.to_le_bytes());
        }
        let track = pcx_mdl::AnimTrack {
            magic: *b"KGAO",
            count: 2,
            interpolation: pcx_mdl::Interpolation::Linear,
            global_seq_id: pcx_mdl::NO_ID,
            raw: [(0u32, 0f32), (100, 1f32)]
                .into_iter()
                .flat_map(|(frame, alpha)| {
                    frame.to_le_bytes().into_iter().chain(alpha.to_le_bytes())
                })
                .collect(),
        };
        let plan = RuntimePlan::checked(RuntimeInput {
            bones: vec![],
            helpers: vec![],
            pivots: pcx_mdl::Pivots(vec![]),
            geosets: (0..2)
                .map(|_| GeosetInput {
                    vertex_count: 0,
                    material_id: 0,
                    matrix_joint_ids: vec![],
                })
                .collect(),
            geoset_animations: vec![pcx_mdl::GeosetAnim {
                offset: 0,
                len: 60,
                flags: 0,
                geoset_id: 1,
                static_alpha: 0.25,
                static_colour: [1.; 3],
                tracks: vec![track],
                trailing: 0,
            }],
            materials: vec![pcx_mdl::Material {
                offset: 0,
                len: data.len() as u32 + 4,
                data,
            }],
            textures: vec![pcx_mdl::Texture {
                slot: 0,
                path: "synthetic".into(),
                flags: 0,
            }],
            texture_animations: vec![],
            global_sequences: vec![],
        })
        .unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&plan, [0, 100]).unwrap();
        let mut world = World::new();
        let mut materials = Assets::<MenuMaterial>::default();
        let unaffected = materials.add(MenuMaterial::default());
        let animated = materials.add(
            crate::menu_material::checked_source_mode(
                StandardMaterial {
                    alpha_mode: AlphaMode::Add,
                    ..default()
                },
                3,
                0,
            )
            .unwrap(),
        );
        let key =
            crate::menu_material::MenuBlendKey::from(&materials.get(&animated).unwrap().extension);
        let unrelated = materials.add(MenuMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE.with_alpha(0.7),
                ..default()
            },
            ..default()
        });
        let first = world
            .spawn((MainMenuSceneEntity, Visibility::Inherited))
            .id();
        let second = world.spawn((MainMenuSceneEntity, Visibility::Hidden)).id();
        world.insert_resource(materials);
        world.insert_resource(Assets::<ParticleMaterial>::default());
        world.insert_resource(Assets::<Mesh>::default());
        let mut time = Time::<Real>::default();
        time.advance_by(std::time::Duration::from_millis(50));
        world.insert_resource(time);
        world.insert_resource(MainMenuScene {
            model: Some(pcx_gfx::LoadedModel {
                name: String::new(),
                minimum_extent: [0.; 3],
                maximum_extent: [0.; 3],
                meshes: vec![],
                bone_names: vec![],
                bone_parents: vec![],
                sequences: vec![],
            }),
            opacity: Some(opacity),
            opacity_materials: vec![
                (0, first, unaffected.clone()),
                (1, second, animated.clone()),
            ],
            duration_ms: 100,
            ..default()
        });
        world.run_system_once(advance).unwrap();
        let materials = world.resource::<Assets<MenuMaterial>>();
        assert_eq!(
            materials.get(&unaffected).unwrap().base.base_color.alpha(),
            1.0
        );
        assert_eq!(
            materials.get(&animated).unwrap().base.base_color.alpha(),
            0.5
        );
        assert_eq!(
            crate::menu_material::MenuBlendKey::from(&materials.get(&animated).unwrap().extension),
            key
        );
        assert_eq!(
            materials.get(&animated).unwrap().base.alpha_mode,
            AlphaMode::Add
        );
        assert_eq!(
            materials.get(&unrelated).unwrap().base.base_color.alpha(),
            0.7
        );
        assert_eq!(
            world.get::<Visibility>(second),
            Some(&Visibility::Inherited)
        );
        world.run_system_once(advance).unwrap();
        assert_eq!(world.get::<Visibility>(second), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(first), Some(&Visibility::Inherited));
    }

    #[test]
    fn geoset_colour_update_follows_geoset_id_without_touching_unrelated_materials() {
        use pcx_gfx::mdx_runtime::{GeosetInput, RuntimeInput, RuntimePlan};
        let mut data = Vec::new();
        for word in [
            0u32,
            0,
            u32::from_le_bytes(*b"LAYS"),
            1,
            28,
            2,
            0,
            0,
            pcx_mdl::NO_ID,
            0,
            1f32.to_bits(),
        ] {
            data.extend(word.to_le_bytes());
        }
        let mut plan = RuntimePlan::checked(RuntimeInput {
            bones: vec![],
            helpers: vec![],
            pivots: pcx_mdl::Pivots(vec![]),
            geosets: (0..2)
                .map(|_| GeosetInput {
                    vertex_count: 0,
                    material_id: 0,
                    matrix_joint_ids: vec![],
                })
                .collect(),
            geoset_animations: vec![pcx_mdl::GeosetAnim {
                offset: 0,
                len: 60,
                flags: 0x2,
                geoset_id: 1,
                static_alpha: 1.0,
                static_colour: [0.25, 0.5, 0.75],
                tracks: vec![],
                trailing: 0,
            }],
            materials: vec![pcx_mdl::Material {
                offset: 0,
                len: data.len() as u32 + 4,
                data,
            }],
            textures: vec![pcx_mdl::Texture {
                slot: 0,
                path: "synthetic".into(),
                flags: 0,
            }],
            texture_animations: vec![],
            global_sequences: vec![],
        })
        .unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&plan, [0, 100]).unwrap();
        let mut materials = Assets::<MenuMaterial>::default();
        let white = materials.add(MenuMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE,
                ..default()
            },
            ..default()
        });
        let tinted = materials.add(MenuMaterial {
            base: StandardMaterial {
                base_color: Color::WHITE,
                ..default()
            },
            ..default()
        });
        let bound = [
            (0usize, Entity::PLACEHOLDER, white.clone()),
            (1, Entity::PLACEHOLDER, tinted.clone()),
        ];
        let unrelated = materials.add(MenuMaterial {
            base: StandardMaterial {
                base_color: Color::srgba(0.1, 0.2, 0.3, 0.4),
                ..default()
            },
            ..default()
        });
        let unrelated_before = materials.get(&unrelated).unwrap().base.base_color;
        materials.get_mut(&white).unwrap().base.base_color = Color::srgba(0.4, 0.5, 0.6, 0.7);
        let before = materials.get(&white).unwrap().base.base_color;
        let invalid = [
            (0usize, Entity::PLACEHOLDER, white.clone()),
            (1, Entity::PLACEHOLDER, Handle::default()),
        ];
        assert!(apply_geoset_colour(&opacity, &invalid, 0, 0, &mut materials).is_err());
        assert_eq!(materials.get(&white).unwrap().base.base_color, before);
        apply_geoset_colour(&opacity, &bound, 0, 0, &mut materials).unwrap();
        assert_eq!(materials.get(&white).unwrap().base.base_color.alpha(), 0.7);
        assert_eq!(
            materials.get(&unrelated).unwrap().base.base_color,
            unrelated_before
        );
        let white_mat = materials.get(&white).unwrap();
        assert_eq!(
            white_mat.base.base_color.to_linear().to_f32_array(),
            [1.0, 1.0, 1.0, 0.7]
        );
        let tinted_mat = materials.get(&tinted).unwrap();
        assert_eq!(
            tinted_mat.base.base_color.to_linear().to_f32_array(),
            [0.25, 0.5, 0.75, 1.0]
        );
        assert!(checked_geoset_colour(1, [f32::INFINITY, 0.5, 0.75], 1.0).is_err());
        assert!(checked_geoset_colour(1, [0.25, 0.5, 0.75], f32::NAN).is_err());
        assert_eq!(
            checked_geoset_colour(1, [f32::MAX, 0.5, 0.75], 1.0)
                .unwrap()
                .to_linear()
                .red,
            f32::MAX
        );
        plan.geoset_animations[0].static_colour = [2.0, 0.5, 0.75];
        let hdr = pcx_gfx::mdx_opacity::OpacityPlan::checked(&plan, [0, 100]).unwrap();
        apply_geoset_colour(&hdr, &bound, 0, 0, &mut materials).unwrap();
        assert_eq!(
            materials
                .get(&tinted)
                .unwrap()
                .base
                .base_color
                .to_linear()
                .red,
            2.0
        );
    }

    #[test]
    #[ignore = "requires PEACECRAFT3_MDX_INSTALL with both original menu models"]
    fn original_menu_import_keeps_authored_helper_parents() {
        let install = std::path::PathBuf::from(
            std::env::var_os("PEACECRAFT3_MDX_INSTALL")
                .expect("explicit original install required"),
        );
        let fog_bytes =
            crate::mainmenu::art_bytes(Some(&install), crate::mainmenu::MENU_FOG_CONFIG)
                .unwrap_or_else(|| {
                    panic!(
                        "{}: missing {}",
                        install.display(),
                        crate::mainmenu::MENU_FOG_CONFIG
                    )
                });
        let fog_table =
            crate::menu_skin::SkinTable::parse(std::str::from_utf8(&fog_bytes).unwrap()).unwrap();
        for expansion in [false, true] {
            let fog =
                crate::menu_fog::MenuFog::checked(&fog_table, usize::from(expansion)).unwrap();
            let source = scene_source(expansion).0;
            let bytes = crate::mainmenu::art_bytes(Some(&install), source)
                .unwrap_or_else(|| panic!("{}: missing {source}", install.display()));
            let parsed = pcx_mdl::Mdlx::parse(&bytes).unwrap();
            let authored_bones = parsed.bones(&bytes).unwrap();
            let authored_helpers = parsed.nodes(&bytes, pcx_mdl::tag::HELP).unwrap();
            assert!(!authored_helpers.is_empty(), "fixture must exercise HELP");
            let textures = load_textures_in(Some(&install), &bytes, scene_source(expansion).2);
            let mut world = World::new();
            let mut meshes = Assets::<Mesh>::default();
            let mut materials = Assets::<MenuMaterial>::default();
            let mut particle_materials = Assets::<ParticleMaterial>::default();
            let mut images = Assets::<Image>::default();
            let info = spawn(
                &mut world.commands(),
                GeosetAssets {
                    meshes: &mut meshes,
                    materials: &mut materials,
                    images: &mut images,
                },
                &mut particle_materials,
                source,
                &bytes,
                &textures,
                (
                    fog,
                    crate::menu_lighting::parameters(Some(&install)).unwrap(),
                    Entrance::Idle,
                ),
            )
            .unwrap();
            world.flush();
            let expected_fog = fog.distance_fog();
            let mut camera_fog =
                world.query_filtered::<&bevy::pbr::DistanceFog, With<MainMenuSceneCamera>>();
            let actual_fog = camera_fog
                .single(&world)
                .expect("exactly one original background fog camera");
            assert_eq!(actual_fog.color, expected_fog.color);
            let (
                bevy::pbr::FogFalloff::Linear { start, end },
                bevy::pbr::FogFalloff::Linear {
                    start: expected_start,
                    end: expected_end,
                },
            ) = (&actual_fog.falloff, &expected_fog.falloff)
            else {
                panic!("source-selected linear fog required");
            };
            assert_eq!((start, end), (expected_start, expected_end));
            let authored_emitters = parsed.particles2(&bytes).unwrap();
            assert_eq!(info.geosets, parsed.geosets(&bytes).unwrap().len());
            let scene_camera = world
                .query_filtered::<Entity, With<MainMenuSceneCamera>>()
                .single(&world)
                .unwrap();
            assert_eq!(
                world.get::<Tonemapping>(scene_camera),
                Some(&Tonemapping::None)
            );
            assert_eq!(
                world.get::<DebandDither>(scene_camera),
                Some(&DebandDither::Disabled)
            );
            let particle_bindings: Vec<_> = world
                .query::<(Entity, &Mesh3d, &MeshMaterial3d<ParticleMaterial>)>()
                .iter(&world)
                .map(|(entity, mesh, material)| (entity, mesh.0.clone(), material.0.clone()))
                .collect();
            let mut admitted_meshes = Vec::new();
            if expansion {
                assert!(
                    !authored_emitters.is_empty(),
                    "TFT fixture must exercise source PRE2"
                );
                assert!(
                    info.particle_gap.is_none(),
                    "TFT PRE2 admission: {:?}",
                    info.particle_gap
                );
                assert_eq!(info.particle_emitters, authored_emitters.len());
            }
            if info.particle_emitters > 0 {
                let order = world
                    .get::<crate::menu_particle_order::SourceOrderView>(scene_camera)
                    .unwrap();
                for (entity, mesh, handle) in &particle_bindings {
                    let record =
                        &order.orders[&bevy::render::sync_world::MainEntity::from(*entity)];
                    assert_eq!(
                        record.kind,
                        crate::menu_particle_order::SourceKind::Particle
                    );
                    let emitter = &authored_emitters[record.ordinal as usize];
                    let material = &particle_materials.get(handle).unwrap().base;
                    let props = emitter.properties();
                    assert_eq!(record.priority_plane, props.priority_plane);
                    assert_eq!(
                        material.unlit,
                        emitter.flags & pcx_gfx::mdx_particles::UNSHADED != 0
                    );
                    assert_eq!(
                        material.fog_enabled,
                        emitter.flags & pcx_gfx::mdx_particles::UNFOGGED == 0
                    );
                    assert_eq!(
                        material.alpha_mode,
                        if props.filter_mode == 0 {
                            AlphaMode::Blend
                        } else {
                            AlphaMode::Add
                        }
                    );
                    assert_eq!(
                        material.base_color_texture.as_ref(),
                        world
                            .resource::<MainMenuScene>()
                            .texture_bindings
                            .images
                            .get(&props.texture_id)
                    );
                    admitted_meshes.push(mesh.clone());
                }
                assert_eq!(admitted_meshes.len(), authored_emitters.len());
            } else {
                assert!(world.resource::<MainMenuScene>().particles.is_none());
                assert!(
                    world
                        .get::<crate::menu_particle_order::SourceOrderView>(scene_camera)
                        .is_none()
                );
            }
            let scene = world.resource::<MainMenuScene>();
            assert_eq!(info.bones, authored_bones.len());
            assert_eq!(info.helpers, authored_helpers.len());
            assert_eq!(scene.bones.len(), info.bones + info.helpers);
            let helper_ids: std::collections::HashSet<_> = authored_helpers
                .iter()
                .map(|helper| helper.object_id)
                .collect();
            assert!(
                authored_bones
                    .iter()
                    .any(|bone| helper_ids.contains(&(bone.parent_id as u32)))
            );
            for helper in &authored_helpers {
                let retained = scene
                    .bones
                    .iter()
                    .find(|joint| joint.object_id == helper.object_id)
                    .expect("HELP must participate in the actual scene hierarchy");
                assert_eq!(retained.parent_id, helper.parent_id);
                assert_eq!(retained.name, helper.name);
                assert_eq!(retained.tracks.len(), helper.tracks.len());
            }
            if expansion {
                use bevy::ecs::system::RunSystemOnce;
                world.insert_resource(meshes);
                world.insert_resource(materials);
                world.insert_resource(particle_materials);
                world.insert_resource(images);
                let mut time = Time::<Real>::default();
                time.advance_by(std::time::Duration::from_secs(1));
                world.insert_resource(time);
                world.run_system_once(advance).unwrap();
                assert!(
                    world
                        .resource::<MainMenuScene>()
                        .particles
                        .as_ref()
                        .unwrap()
                        .enabled()
                );
                let mesh_assets = world.resource::<Assets<Mesh>>();
                assert!(
                    admitted_meshes.iter().any(|handle| mesh_assets
                        .get(handle)
                        .unwrap()
                        .count_vertices()
                        > 0),
                    "actual TFT source must produce scene mesh vertices; this is an ECS gate, not rendered acceptance"
                );
            }
        }
    }

    #[test]
    fn expansion_selects_its_shipped_scene_and_separate_texture_namespace() {
        let (path, served, directory) = scene_source(true);
        assert_eq!(path, r"UI\Glues\MainMenu\MainMenu3D_Exp\MainMenu3D_Exp.mdx");
        assert_eq!(served, "menu3d-exp/mainmenu3d_exp.mdx");
        assert_eq!(
            texture_served_name_in(r"Textures\SKY2.blp", directory),
            "menu3d-exp/sky2.blp"
        );
        assert_eq!(
            scene_source(false),
            (SCENE_ART, MODEL_SERVED_NAME, TEXTURE_DIR)
        );
        assert_ne!(
            texture_served_name_in(r"Textures\SKY2.blp", directory),
            texture_served_name(r"Textures\SKY2.blp")
        );
    }

    #[test]
    fn base_scene_accepts_the_authored_unversioned_skin_binding() {
        let skin = crate::menu_skin::SkinTable::parse(
            "[Default]\nGlueSpriteLayerBackground=UI\\Glues\\MainMenu\\MainMenu3d\\MainMenu3d.mdl\n",
        )
        .unwrap();
        assert_eq!(skin_scene_source(&skin, false).unwrap(), SCENE_ART);
        assert!(skin_scene_source(&skin, true).is_err());
    }

    #[test]
    fn global_clock_keeps_fractional_milliseconds_across_frames() {
        use bevy::ecs::system::RunSystemOnce;
        let mut world = World::new();
        let mut time = Time::<Real>::default();
        time.advance_by(std::time::Duration::from_nanos(16_666_667));
        world.insert_resource(time);
        world.insert_resource(Assets::<Mesh>::default());
        world.insert_resource(Assets::<MenuMaterial>::default());
        world.insert_resource(Assets::<ParticleMaterial>::default());
        world.insert_resource(MainMenuScene {
            model: Some(pcx_gfx::LoadedModel {
                name: String::new(),
                minimum_extent: [0.0; 3],
                maximum_extent: [0.0; 3],
                meshes: Vec::new(),
                bone_names: Vec::new(),
                bone_parents: Vec::new(),
                sequences: Vec::new(),
            }),
            duration_ms: 16_667,
            ..default()
        });
        for _ in 0..60 {
            world.run_system_once(advance).unwrap();
        }
        assert_eq!(world.resource::<MainMenuScene>().elapsed.as_millis(), 1_000);
    }

    fn scene_bytes() -> Option<Vec<u8>> {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .join("wc3/game/app");
        if !ws.is_dir() {
            return None;
        }
        crate::mainmenu::art_bytes(Some(&ws), SCENE_ART)
    }

    /// The served name is derived, so it is the one thing the page and Rust must
    /// agree on exactly. Case is folded for that reason.
    #[test]
    fn the_served_name_is_lowercased_and_flat() {
        assert_eq!(
            texture_served_name(r"ui\Glues\MainMenu\MainMenu3d\Wetrock1.blp"),
            "menu3d/wetrock1.blp"
        );
        assert_eq!(
            texture_served_name("Textures/Dirt2c.blp"),
            "menu3d/dirt2c.blp"
        );
    }

    /// The scene is the one the FDF names, and its texture list comes from the
    /// model rather than a hand-copy.
    #[test]
    fn the_scene_names_its_own_textures() {
        let Some(bytes) = scene_bytes() else { return };
        let names = texture_served_names(&bytes);
        assert_eq!(names.len(), 33, "the model's TEXS count");
        assert!(
            names
                .iter()
                .all(|n| n.starts_with("menu3d/") && n.ends_with(".blp")),
            "every name is served under menu3d/"
        );
        // No duplicates: a repeated basename would make two geosets share one
        // served name and one of them would draw with the wrong texture.
        let mut sorted = names.clone();
        sorted.sort();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "served names are unique");
    }

    /// The clip the background plays is the first looping `Stand`, and it is the
    /// 16,667 ms one the model declares — not a hand-picked duration.
    #[test]
    fn the_entry_clip_is_the_first_looping_stand() {
        let Some(bytes) = scene_bytes() else { return };
        let m = pcx_mdl::Mdlx::parse(&bytes).expect("parses");
        let seqs = m.sequences(&bytes).expect("sequences");
        let stand = seqs
            .iter()
            .find(|s| s.name == "Stand" && !s.non_looping)
            .expect("a looping Stand");
        assert_eq!(stand.interval_start, 0);
        assert_eq!(stand.duration(), 16_667);
    }

    /// Every texture the model names must be one the loader can serve, and the
    /// geometry must be the size the earlier measurement established. This is
    /// the gate that stops "the background renders" being claimed while most of
    /// it is flat-shaded.
    #[test]
    fn every_named_texture_is_readable_and_decodes() {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("wc3/game/app");
        if !ws.is_dir() {
            return;
        }
        let bytes = crate::mainmenu::art_bytes(Some(&ws), SCENE_ART).expect("the scene is present");
        let textures = load_textures(Some(&ws), &bytes);
        assert_eq!(
            textures.len(),
            33,
            "all 33 textures read and decode; got {}",
            textures.len()
        );
    }

    /// The scene's geometry, as measured: 33 geosets and 9,307 vertices.
    #[test]
    fn the_scene_geometry_is_the_measured_size() {
        let Some(bytes) = scene_bytes() else { return };
        let model = pcx_gfx::load_model(&bytes, SCENE_ART).expect("loads");
        assert_eq!(model.meshes.len(), 33, "geosets");
        let verts: usize = model.meshes.iter().map(|m| m.positions.len()).sum();
        assert_eq!(verts, 9_307, "vertices");
    }

    /// The scene's layers really are one per material, which is the assumption
    /// the single-material path rests on. If a model change puts two layers on a
    /// material, this fails rather than the second layer vanishing.
    #[test]
    fn every_scene_material_carries_exactly_one_layer() {
        let Some(bytes) = scene_bytes() else { return };
        let m = pcx_mdl::Mdlx::parse(&bytes).expect("parses");
        let materials = m.materials(&bytes).expect("materials");
        assert_eq!(materials.len(), 31, "the scene's material count");
        for (i, mat) in materials.iter().enumerate() {
            assert_eq!(
                mat.tex_layers().len(),
                1,
                "material {i} has more than one layer, so this path loses one"
            );
        }
    }

    /// Source layer fields determine the scene material state.
    #[test]
    fn the_layer_flags_are_the_measured_ones() {
        let Some(bytes) = scene_bytes() else { return };
        let m = pcx_mdl::Mdlx::parse(&bytes).expect("parses");
        let materials = m.materials(&bytes).expect("materials");
        let all: Vec<_> = (0..materials.len())
            .map(|i| layer_flags(&materials, i))
            .collect();

        let opaque = all
            .iter()
            .filter(|f| f.alpha_mode == AlphaMode::Opaque)
            .count();
        let blend = all
            .iter()
            .filter(|f| f.alpha_mode == AlphaMode::Blend)
            .count();
        let add = all
            .iter()
            .filter(|f| f.alpha_mode == AlphaMode::Add)
            .count();
        let filter_count = |mode| {
            materials
                .iter()
                .flat_map(|material| material.tex_layers())
                .filter(|layer| layer.filter_mode == mode)
                .count()
        };
        let masked = all
            .iter()
            .filter(|f| f.alpha_mode == AlphaMode::Mask(0.75))
            .count();
        assert_eq!(opaque, filter_count(0), "filterMode 0");
        assert_eq!(masked, filter_count(1), "filterMode 1");
        assert_eq!(blend, filter_count(2), "filterMode 2");
        assert_eq!(add, filter_count(3) + filter_count(4), "filterMode 3 and 4");
        assert_eq!(
            all.iter().filter(|f| f.unshaded).count(),
            materials
                .iter()
                .flat_map(|material| material.tex_layers())
                .filter(|layer| layer.shading_flags & 1 != 0)
                .count(),
            "shadingFlags bit 0"
        );
        // Mode 3 now follows the observed source-alpha equation directly.
        let gaps: Vec<BlendGap> = all.iter().filter_map(|f| f.blend_gap).collect();
        assert_eq!(gaps.len(), filter_count(6));

        for (material, flags) in materials.iter().zip(&all) {
            assert_eq!(
                flags.alpha,
                material.checked_layers().unwrap()[0]
                    .properties
                    .static_alpha
            );
        }
    }

    /// The scene uses the checked decoder's alpha, not the coordinate-id word.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen::prelude::wasm_bindgen]
    pub fn menu_sampler_synthetic_check() -> u32 {
        super::texture_selection_tests::same_path_distinct_texs_keep_samplers();
        1
    }

    #[test]
    fn checked_layer_alpha_reaches_scene_materials() {
        let Some(bytes) = scene_bytes() else { return };
        let m = pcx_mdl::Mdlx::parse(&bytes).expect("parses");
        let materials = m.materials(&bytes).expect("materials");
        for mat in &materials {
            let layer = mat.checked_layers().expect("valid layers").remove(0);
            assert_eq!(layer_static_alpha(mat), Some(layer.properties.static_alpha));
            assert!(layer.properties.static_alpha > 0.0);
        }
    }

    /// Every `filterMode` word's mapping, pinned. The two gaps are asserted
    /// as gaps: a change that silently drops one would make the scene look
    /// closer to right while being further from the original.
    #[test]
    fn the_blend_mapping_preserves_other_modes_and_gaps() {
        assert_eq!(alpha_mode_of(0), (AlphaMode::Opaque, None));
        assert_eq!(alpha_mode_of(1), (AlphaMode::Mask(0.75), None));
        assert_eq!(alpha_mode_of(2), (AlphaMode::Blend, None));
        assert_eq!(alpha_mode_of(3), (AlphaMode::Add, None));
        // Mode 4 is `SRC_ALPHA / ONE`, which is exactly what Bevy's `Add` does.
        assert_eq!(alpha_mode_of(4), (AlphaMode::Add, None));
        assert_eq!(alpha_mode_of(5), (AlphaMode::Multiply, None));
        assert_eq!(
            alpha_mode_of(6),
            (AlphaMode::Opaque, Some(BlendGap::Modulate2x))
        );
    }

    /// The camera and lights are the model's, not defaults.
    #[test]
    fn the_scene_supplies_its_own_camera_and_lights() {
        let Some(bytes) = scene_bytes() else { return };
        let m = pcx_mdl::Mdlx::parse(&bytes).expect("parses");
        let cameras = m.cameras(&bytes).expect("cameras");
        assert_eq!(cameras.len(), 1, "the model's one camera");
        assert!(cameras[0].far > cameras[0].near, "a usable clip range");
        let lights = m.lights(&bytes).expect("lights");
        assert!(!lights.is_empty(), "the model carries its own lights");
    }
}

#[cfg(test)]
mod global_seq_tests {
    use super::*;

    #[test]
    fn borrowed_tracks_preserve_clock_fallbacks_and_duplicate_order_bit_for_bit() {
        use pcx_mdl::{Bone, BoneTrack, Interpolation, Pose, TrackKind};
        let mut bone = Bone {
            offset: 0,
            span: 0,
            name: String::new(),
            object_id: 0,
            parent_id: -1,
            flags: 0,
            tracks: vec![],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        fn previous(bone: &Bone, sequence: u32, elapsed: u32, durations: &[u32]) -> Pose {
            if bone.tracks.iter().all(|t| t.global_sequence_id < 0) {
                return pcx_mdl::sample_bone_pose(bone, sequence);
            }
            let mut pose = Pose::default();
            for track in &bone.tracks {
                let frame = match u32::try_from(track.global_sequence_id) {
                    Ok(id) => match durations.get(id as usize).copied().unwrap_or(0) {
                        0 => sequence,
                        d => elapsed % d,
                    },
                    Err(_) => sequence,
                };
                let one = Bone {
                    tracks: vec![track.clone()],
                    ..bone.clone()
                };
                let sampled = pcx_mdl::sample_bone_pose(&one, frame);
                match track.kind {
                    TrackKind::Translation => pose.translation = sampled.translation,
                    TrackKind::Rotation => pose.rotation = sampled.rotation,
                    TrackKind::Scaling => pose.scale = sampled.scale,
                }
            }
            pose
        }
        fn bits(pose: Pose) -> [u32; 10] {
            let mut bits = [0; 10];
            for (out, value) in bits.iter_mut().zip(
                pose.translation
                    .into_iter()
                    .chain(pose.rotation)
                    .chain(pose.scale),
            ) {
                *out = value.to_bits();
            }
            bits
        }
        for interpolation in [
            Interpolation::None,
            Interpolation::Linear,
            Interpolation::Hermite,
            Interpolation::Bezier,
        ] {
            bone.tracks.clear();
            for (kind, global) in [
                (TrackKind::Translation, -1),
                (TrackKind::Rotation, 0),
                (TrackKind::Scaling, 1),
                (TrackKind::Translation, 3),
            ] {
                let width = if kind == TrackKind::Rotation { 4 } else { 3 };
                let tangents = matches!(
                    interpolation,
                    Interpolation::Hermite | Interpolation::Bezier
                );
                let mut raw = vec![];
                for (frame, value) in [(0_u32, 2_f32), (100, 6.)] {
                    raw.extend(frame.to_le_bytes());
                    for base in [value, -3., 9.]
                        .into_iter()
                        .take(if tangents { 3 } else { 1 })
                    {
                        for component in 0..width {
                            raw.extend((base + component as f32).to_le_bytes());
                        }
                    }
                }
                bone.tracks.push(BoneTrack {
                    kind,
                    count: 2,
                    interpolation,
                    global_sequence_id: global,
                    offset: 0,
                    stride: 4 + width * 4 * if tangents { 3 } else { 1 },
                    raw,
                });
            }
            for durations in [&[][..], &[100, 0][..], &[100, 75, 90, 80][..]] {
                for (sequence, elapsed) in [(0, 0), (50, 125), (100, 200), (101, u32::MAX)] {
                    assert_eq!(
                        bits(tracked_pose(
                            &bone,
                            sequence,
                            elapsed,
                            durations,
                            [0, u32::MAX]
                        )),
                        bits(previous(&bone, sequence, elapsed, durations))
                    );
                }
            }
            for t in &mut bone.tracks {
                t.global_sequence_id = -1;
            }
            bone.tracks[3].raw[4..8].copy_from_slice(&20_f32.to_le_bytes());
            assert_eq!(
                tracked_pose(&bone, 0, 125, &[100], [0, u32::MAX]).translation[0],
                2.
            );
            bone.tracks[1].global_sequence_id = 0;
            assert_eq!(
                tracked_pose(&bone, 0, 125, &[100], [0, u32::MAX]).translation[0],
                20.
            );
        }
    }

    #[test]
    fn local_nodes_without_selected_keys_keep_identity_beside_global_animation() {
        use pcx_mdl::{Bone, BoneTrack, Interpolation, Pose, TrackKind};
        let mut raw = vec![];
        for frame in [120_u32, 180] {
            raw.extend(frame.to_le_bytes());
            for value in [8_f32, 9., 10.] {
                raw.extend(value.to_le_bytes());
            }
        }
        let local = BoneTrack {
            kind: TrackKind::Translation,
            count: 2,
            interpolation: Interpolation::Linear,
            global_sequence_id: -1,
            offset: 0,
            stride: 16,
            raw,
        };
        let mut bone = Bone {
            offset: 0,
            span: 0,
            name: String::new(),
            object_id: 0,
            parent_id: -1,
            flags: 0,
            tracks: vec![local.clone()],
            geoset_id: -1,
            geoset_anim_id: -1,
        };
        assert_eq!(tracked_pose(&bone, 50, 150, &[], [0, 100]), Pose::default());
        assert_eq!(
            tracked_pose(&bone, 150, 150, &[], [120, 180]).translation,
            [8., 9., 10.]
        );
        bone.tracks.push(BoneTrack {
            kind: TrackKind::Scaling,
            global_sequence_id: 0,
            ..local
        });
        let pose = tracked_pose(&bone, 50, 150, &[200], [0, 100]);
        assert_eq!(pose.translation, [0.; 3]);
        assert_eq!(pose.scale, [8., 9., 10.]);
    }

    fn scene() -> Option<(Vec<u8>, pcx_mdl::Mdlx)> {
        let ws = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .join("wc3/game/app");
        if !ws.is_dir() {
            return None;
        }
        let bytes = crate::mainmenu::art_bytes(Some(&ws), SCENE_ART)?;
        let m = pcx_mdl::Mdlx::parse(&bytes).ok()?;
        Some((bytes, m))
    }

    /// The number that makes the bug real: more than half the scene's bone
    /// tracks are global, so sampling them on the clip clock is not an edge case.
    #[test]
    fn most_of_the_scenes_tracks_are_global() {
        let Some((bytes, m)) = scene() else { return };
        let bones = m.bones(&bytes).expect("bones");
        let total: usize = bones.iter().map(|b| b.tracks.len()).sum();
        let global = bones
            .iter()
            .flat_map(|b| b.tracks.iter())
            .filter(|t| t.global_sequence_id >= 0)
            .count();
        assert_eq!(total, 482, "bone tracks");
        assert_eq!(global, 258, "global-sequence tracks");
        assert!(global * 2 > total, "they are the majority");
    }

    /// `GLBS` is a plain duration array here, and its length is exactly one more
    /// than the largest id the tracks use.
    #[test]
    fn the_glbs_durations_cover_every_id_used() {
        let Some((bytes, m)) = scene() else { return };
        let durations = pcx_gfx::mdx_runtime::RuntimePlan::parse(&bytes)
            .expect("checked runtime plan")
            .global_sequences;
        assert_eq!(durations.len(), 37, "148 bytes / 4");
        let bones = m.bones(&bytes).expect("bones");
        let max_id = bones
            .iter()
            .flat_map(|b| b.tracks.iter())
            .map(|t| t.global_sequence_id)
            .max()
            .expect("a global id");
        assert_eq!(max_id, 36, "the largest id");
        assert!(durations[max_id as usize] > 0, "and it has a duration");
    }

    #[test]
    fn source_lights_have_finite_state_and_authored_pivots() {
        let Some((bytes, m)) = scene() else { return };
        let lights = m.lights(&bytes).expect("lights");
        let pivots = m.pivots(&bytes).expect("pivots");
        assert!(!lights.is_empty());
        for l in &lights {
            assert!(l.intensity.is_finite() && l.ambient_intensity.is_finite());
            assert!(
                l.colour
                    .iter()
                    .chain(&l.ambient_colour)
                    .all(|v| v.is_finite())
            );
            assert!(
                pivots
                    .position(l.object_id)
                    .expect("authored pivot")
                    .iter()
                    .all(|v| v.is_finite())
            );
        }
    }
}

#[cfg(test)]
mod texture_selection_tests {
    use super::*;
    use bevy::asset::{AssetApp, AssetEvent, AssetPlugin};
    use bevy::ecs::{message::Messages, world::CommandQueue};
    use bevy::image::{ImageAddressMode, ImageSampler};
    use pcx_gfx::mdx_runtime::{GeosetInput, RuntimeInput, RuntimePlan};
    use pcx_mdl::{Interpolation, Material, NO_ID, Pivots, Texture, TextureFrameTrack};

    fn track(global: u32, keys: &[(i32, u32)]) -> TextureFrameTrack {
        TextureFrameTrack {
            interpolation: Interpolation::None,
            global_seq_id: global,
            keys: keys.to_vec(),
        }
    }
    fn material(base: u32, tracks: &[TextureFrameTrack]) -> Material {
        material_with_flags(base, tracks, 2, 1)
    }
    fn material_with_flags(
        base: u32,
        tracks: &[TextureFrameTrack],
        filter_mode: u32,
        shading_flags: u32,
    ) -> Material {
        let mut layer = Vec::new();
        for word in [
            filter_mode,
            shading_flags,
            base,
            NO_ID,
            0,
            0.25_f32.to_bits(),
        ] {
            layer.extend(word.to_le_bytes());
        }
        for track in tracks {
            layer.extend(b"KMTF");
            for word in [
                track.keys.len() as u32,
                track.interpolation as u32,
                track.global_seq_id,
            ] {
                layer.extend(word.to_le_bytes());
            }
            for &(frame, id) in &track.keys {
                layer.extend(frame.to_le_bytes());
                layer.extend(id.to_le_bytes());
            }
        }
        let mut data = vec![0; 8];
        data.extend(b"LAYS");
        data.extend(1_u32.to_le_bytes());
        data.extend((layer.len() as u32 + 4).to_le_bytes());
        data.extend(layer);
        Material {
            offset: 0,
            len: data.len() as u32 + 4,
            data,
        }
    }
    struct Fixture {
        runtime: RuntimePlan,
        bytes: Vec<u8>,
        model: pcx_gfx::LoadedModel,
        textures: Vec<pcx_gfx::LoadedTexture>,
    }
    fn fixture(tracks: &[TextureFrameTrack]) -> Fixture {
        fixture_with_materials(vec![material(1, tracks), material(7, &[])])
    }
    fn fixture_with_materials(materials: Vec<Material>) -> Fixture {
        let mut bytes = b"MDLX".to_vec();
        bytes.extend(b"VERS");
        bytes.extend(4_u32.to_le_bytes());
        bytes.extend(800_u32.to_le_bytes());
        bytes.extend(b"MTLS");
        bytes.extend(materials.iter().map(|m| m.len).sum::<u32>().to_le_bytes());
        for m in &materials {
            bytes.extend(m.len.to_le_bytes());
            bytes.extend(&m.data);
        }
        let textures: Vec<_> = (0..9)
            .map(|id| Texture {
                slot: 0,
                path: match id {
                    1 => "Static.blp",
                    2 | 5 => "Synthetic\\Shared.blp",
                    7 => "Other.blp",
                    _ => "Unused.blp",
                }
                .into(),
                flags: if id == 5 { 3 } else { 0 },
            })
            .collect();
        let mut runtime = RuntimePlan::checked(RuntimeInput {
            bones: vec![],
            helpers: vec![],
            pivots: Pivots::default(),
            geosets: (0..2)
                .map(|id| GeosetInput {
                    vertex_count: 3,
                    material_id: id,
                    matrix_joint_ids: vec![],
                })
                .collect(),
            geoset_animations: vec![],
            materials,
            textures,
            texture_animations: vec![],
            global_sequences: vec![13],
        })
        .unwrap();
        // Each synthetic loaded mesh below declares one authored UV set.
        runtime.uv_set_counts = vec![Some(1); runtime.geosets.len()];
        let model = pcx_gfx::LoadedModel {
            name: "synthetic".into(),
            minimum_extent: [0.; 3],
            maximum_extent: [1.; 3],
            bone_names: vec![],
            bone_parents: vec![],
            sequences: vec![],
            meshes: (0..2)
                .map(|id| pcx_gfx::LoadedMesh {
                    positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]],
                    normals: vec![[0., 0., 1.]; 3],
                    tex_coords: vec![[0., 0.], [1., 0.], [0., 1.]],
                    indices: vec![0, 1, 2],
                    vertex_groups: vec![0; 3],
                    bone_indices: vec![],
                    group_counts: vec![],
                    geoset: id,
                    material_id: id as u32,
                })
                .collect(),
        };
        let textures = [
            ("Static.blp", [255, 0, 0, 255]),
            ("synthetic/shared.blp", [0, 255, 0, 255]),
            ("Other.blp", [0, 0, 255, 255]),
        ]
        .into_iter()
        .map(|(source, rgba)| pcx_gfx::LoadedTexture {
            mipmaps: Vec::new(),
            width: 1,
            height: 1,
            rgba: rgba.to_vec(),
            source: source.into(),
        })
        .collect();
        Fixture {
            runtime,
            bytes,
            model,
            textures,
        }
    }
    struct Spawned {
        world: World,
        meshes: Assets<Mesh>,
        materials: Assets<MenuMaterial>,
        images: Assets<Image>,
        result: Result<Geosets, SceneError>,
    }
    fn spawn_parts(
        source: &str,
        runtime: &RuntimePlan,
        bytes: &[u8],
        model: &pcx_gfx::LoadedModel,
        textures: &[pcx_gfx::LoadedTexture],
        interval: [u32; 2],
    ) -> Spawned {
        let selection = texture_selection(runtime, interval, "synthetic").unwrap();
        let uv_translation =
            pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(runtime, interval, source)
                .unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(runtime, interval).unwrap();
        let m = pcx_mdl::Mdlx::parse(bytes).unwrap();
        let mut world = World::new();
        let mut queue = CommandQueue::default();
        let mut meshes = Assets::default();
        let mut materials = Assets::default();
        let mut images = Assets::default();
        let result = spawn_geosets(
            &mut Commands::new(&mut queue, &world),
            GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            GeosetSource {
                m: &m,
                bytes,
                source,
                model,
                textures,
                runtime,
                selection: &selection,
                uv_translation: &uv_translation,
                native_cutout_reference: None,
                material_layers: None,
                culls_back_faces: false,
            },
            &opacity,
            interval[0],
            &mut SceneInfo::default(),
            Transform::default(),
        );
        queue.apply(&mut world);
        Spawned {
            world,
            meshes,
            materials,
            images,
            result,
        }
    }
    #[test]
    fn shared_geoset_spawn_preserves_unfogged_and_unshaded_independently() {
        let mut f = fixture(&[]);
        f.runtime.materials[0].layers[0].properties.shading_flags = 0x21;
        f.runtime.materials[1].layers[0].properties.shading_flags = 0x01;
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        assert!(
            !spawned
                .materials
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .fog_enabled
        );
        assert!(
            spawned
                .materials
                .get(&geosets.bound[1].2)
                .unwrap()
                .base
                .fog_enabled
        );
    }

    #[test]
    fn unbound_meshes_release_cpu_data_unless_source_lighting_needs_it() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[], 2, 1),
            material_with_flags(7, &[], 2, 0),
        ]);
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        assert_eq!(
            spawned.meshes.get(&geosets.handles[0]).unwrap().asset_usage,
            bevy::asset::RenderAssetUsages::RENDER_WORLD
        );
        assert!(
            spawned
                .meshes
                .get(&geosets.handles[1])
                .unwrap()
                .asset_usage
                .contains(bevy::asset::RenderAssetUsages::MAIN_WORLD)
        );
    }

    #[test]
    fn additive_source_material_does_not_add_fog_color_or_change_authored_alpha() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[], 3, 0x10),
            material_with_flags(7, &[], 2, 0x10),
        ]);
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let additive = spawned.materials.get(&geosets.bound[0].2).unwrap();
        let blended = spawned.materials.get(&geosets.bound[1].2).unwrap();
        assert!(!additive.base.fog_enabled);
        assert!(blended.base.fog_enabled);
        assert_eq!(additive.base.alpha_mode, AlphaMode::Add);
        assert_eq!(additive.base.base_color.alpha(), 0.25);
        assert_eq!(blended.base.base_color.alpha(), 0.25);
        assert!(!additive.base.unlit);
    }

    #[test]
    fn unsupported_or_inconsistent_later_blend_refuses_before_any_model_write() {
        for mode in [7, 3] {
            let mut f = fixture(&[]);
            f.runtime.materials[1].layers[0].properties.filter_mode = mode;
            let mut spawned = spawn(&f);
            let error = spawned
                .result
                .err()
                .expect("unadmitted blend published")
                .to_string();
            assert!(error.contains("synthetic: geoset 1 material 1"), "{error}");
            assert_eq!(rendered_entities(&mut spawned.world), 0);
            assert!(spawned.meshes.is_empty());
            assert!(spawned.materials.is_empty());
            assert!(spawned.images.is_empty());
        }
    }

    #[test]
    fn campaign_culling_keeps_two_sided_layers_and_scenery_unculled() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[], 0, 0x00),
            material_with_flags(2, &[], 0, TWO_SIDED),
        ]);
        let m = pcx_mdl::Mdlx::parse(&f.bytes).unwrap();
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic").unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&f.runtime, [100, 117]).unwrap();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "synthetic",
        )
        .unwrap();
        let mut source = GeosetSource {
            m: &m,
            bytes: &f.bytes,
            source: "synthetic",
            model: &f.model,
            textures: &f.textures,
            runtime: &f.runtime,
            selection: &selection,
            uv_translation: &uv,
            native_cutout_reference: Some(0.61),
            material_layers: None,
            culls_back_faces: true,
        };
        let prepared = preflight_geosets(&source, &opacity, 100).unwrap();
        assert_eq!(
            prepared.initial[0].1.base.cull_mode,
            Some(bevy::render::render_resource::Face::Back)
        );
        assert_eq!(prepared.initial[1].1.base.cull_mode, None);
        source.culls_back_faces = false;
        let prepared = preflight_geosets(&source, &opacity, 100).unwrap();
        assert_eq!(prepared.initial[0].1.base.cull_mode, None);
        assert_eq!(prepared.initial[1].1.base.cull_mode, None);
    }

    #[test]
    fn native_cutout_binding_reaches_shared_geoset_preparation() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[], 1, 0x10),
            material_with_flags(7, &[], 2, 0x10),
        ]);
        let m = pcx_mdl::Mdlx::parse(&f.bytes).unwrap();
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic").unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&f.runtime, [100, 117]).unwrap();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "synthetic",
        )
        .unwrap();
        let mut source = GeosetSource {
            m: &m,
            bytes: &f.bytes,
            source: "synthetic",
            model: &f.model,
            textures: &f.textures,
            runtime: &f.runtime,
            selection: &selection,
            uv_translation: &uv,
            native_cutout_reference: Some(0.61),
            material_layers: None,
            culls_back_faces: false,
        };
        let prepared = preflight_geosets(&source, &opacity, 100).unwrap();
        assert_eq!(prepared.initial[0].1.base.alpha_mode, AlphaMode::Mask(0.61));
        assert_eq!(prepared.initial[0].1.base.base_color.alpha(), 0.25);
        assert_eq!(prepared.initial[1].1.base.alpha_mode, AlphaMode::Blend);
        source.native_cutout_reference = Some(f32::NAN);
        assert!(preflight_geosets(&source, &opacity, 100).is_err());
    }

    #[test]
    fn transparent_source_layer_spawns_cutout_with_authored_opacity() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[], 1, 0x10),
            material_with_flags(7, &[], 2, 0x10),
        ]);
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let cutout = spawned.materials.get(&geosets.bound[0].2).unwrap();
        let blended = spawned.materials.get(&geosets.bound[1].2).unwrap();
        assert_eq!(cutout.base.alpha_mode, AlphaMode::Mask(0.75));
        assert_eq!(blended.base.alpha_mode, AlphaMode::Blend);
        assert_eq!(cutout.base.base_color.alpha(), 0.25);
        assert_eq!(blended.base.base_color.alpha(), 0.25);
        assert!(cutout.base.fog_enabled);
        assert!(!cutout.base.unlit);
    }

    fn rendered_entities(world: &mut World) -> usize {
        world
            .query::<(&Mesh3d, &MeshMaterial3d<MenuMaterial>)>()
            .iter(world)
            .count()
    }
    fn spawn(f: &Fixture) -> Spawned {
        spawn_parts(
            "synthetic",
            &f.runtime,
            &f.bytes,
            &f.model,
            &f.textures,
            [100, 117],
        )
    }
    fn material_events(app: &mut App) -> Vec<AssetEvent<MenuMaterial>> {
        app.update();
        app.world_mut()
            .resource_mut::<Messages<AssetEvent<MenuMaterial>>>()
            .drain()
            .collect()
    }
    fn event_app(materials: Assets<MenuMaterial>) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<MenuMaterial>();
        app.init_asset::<ParticleMaterial>();
        app.insert_resource(materials);
        material_events(&mut app);
        app
    }

    #[test]
    pub(super) fn same_path_distinct_texs_keep_samplers() {
        let f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
        let mut spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        assert_ne!(geosets.textures.images[&2], geosets.textures.images[&5]);
        assert_eq!(
            geosets.textures.materials[0].last_texture, 2,
            "spawn incorrectly bound static TEXS 1"
        );
        assert_eq!(
            spawned
                .materials
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .base_color_texture
                .as_ref(),
            Some(&geosets.textures.images[&2])
        );
        let a = spawned.images.get(&geosets.textures.images[&2]).unwrap();
        let b = spawned.images.get(&geosets.textures.images[&5]).unwrap();
        assert_eq!(a.data, b.data);
        assert!(matches!(a.sampler, ImageSampler::Default));
        let ImageSampler::Descriptor(s) = &b.sampler else {
            panic!("lost selected TEXS sampler")
        };
        assert_eq!(s.address_mode_u, ImageAddressMode::Repeat);
        assert_eq!(s.address_mode_v, ImageAddressMode::Repeat);
        assert_eq!(rendered_entities(&mut spawned.world), 2);
        assert_eq!(spawned.meshes.len(), 2);
    }

    #[test]
    fn same_canonical_path_and_flags_share_backing_without_merging_texs_ids() {
        let mut f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
        f.runtime.textures[5].flags = f.runtime.textures[2].flags;
        f.runtime.textures[5].path = "SYNTHETIC/SHARED.BLP".into();
        let spawned = spawn(&f);
        let mut geosets = spawned.result.unwrap();
        let mut app = event_app(spawned.materials);
        assert!(geosets.textures.images.contains_key(&2));
        assert!(geosets.textures.images.contains_key(&5));
        assert_eq!(geosets.textures.images.len(), 4);
        assert_eq!(
            spawned.images.len(),
            3,
            "identical sampler/image allocated twice"
        );
        assert_eq!(geosets.textures.images[&2], geosets.textures.images[&5]);
        assert_eq!(geosets.textures.materials[0].last_texture, 2);
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic").unwrap();
        apply_texture_selection(
            &selection,
            &mut geosets.textures,
            103,
            7,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap();
        assert!(
            material_events(&mut app)
                .iter()
                .all(|event| !matches!(event, AssetEvent::Modified { .. })),
            "equal backing image dirtied a material"
        );
        assert_eq!(
            geosets.textures.materials[0].last_texture, 5,
            "backing-image equality collapsed authored selection identity"
        );
        assert_eq!(
            app.world()
                .resource::<Assets<MenuMaterial>>()
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .base_color_texture
                .as_ref(),
            Some(&geosets.textures.images[&5])
        );
    }

    #[test]
    fn global_clock_and_actual_asset_events_preserve_other_material_fields() {
        let f = fixture_with_materials(vec![
            material_with_flags(1, &[track(0, &[(0, 2), (7, 5)])], 3, 1),
            material(7, &[]),
        ]);
        let spawned = spawn(&f);
        let mut geosets = spawned.result.unwrap();
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic").unwrap();
        let handle = geosets.bound[0].2.clone();
        let other = geosets.bound[1].2.clone();
        let initial = spawned.materials.get(&handle).unwrap().clone();
        let other_image = spawned
            .materials
            .get(&other)
            .unwrap()
            .base
            .base_color_texture
            .clone();
        let mut app = event_app(spawned.materials);
        for (elapsed, id, changed) in [
            (6, 2, false),
            (7, 5, true),
            (12, 5, false),
            (13, 2, true),
            (20, 5, true),
            (20, 5, false),
        ] {
            apply_texture_selection(
                &selection,
                &mut geosets.textures,
                103,
                elapsed,
                &mut app.world_mut().resource_mut(),
            )
            .unwrap();
            let events = material_events(&mut app);
            let modified: Vec<_> = events
                .iter()
                .filter(|e| matches!(e, AssetEvent::Modified { .. }))
                .collect();
            assert_eq!(modified.len(), usize::from(changed), "elapsed={elapsed}");
            if changed {
                assert!(modified[0].is_modified(handle.id()));
            }
            let assets = app.world().resource::<Assets<MenuMaterial>>();
            let current = assets.get(&handle).unwrap();
            assert_eq!(
                current.base.base_color_texture.as_ref(),
                Some(&geosets.textures.images[&id])
            );
            assert_eq!(current.base.base_color, initial.base.base_color);
            assert_eq!(current.base.alpha_mode, initial.base.alpha_mode);
            assert_eq!(
                crate::menu_material::MenuBlendKey::from(&current.extension),
                crate::menu_material::MenuBlendKey::from(&initial.extension)
            );
            assert_eq!(current.base.unlit, initial.base.unlit);
            assert_eq!(
                current.base.perceptual_roughness,
                initial.base.perceptual_roughness
            );
            assert_eq!(current.base.cull_mode, initial.base.cull_mode);
            assert_eq!(
                assets.get(&other).unwrap().base.base_color_texture,
                other_image
            );
        }
        let expected = selection.sample(0, 103, u64::MAX).unwrap();
        apply_texture_selection(
            &selection,
            &mut geosets.textures,
            103,
            u64::MAX,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap();
        assert_eq!(geosets.textures.materials[0].last_texture, expected);
        assert_ne!(
            selection.sample(0, 103, u64::MAX),
            selection.sample(0, 103, u64::MAX as u32 as u64),
            "synthetic long clock must discriminate truncation"
        );
    }

    #[test]
    fn every_dependency_refuses_before_any_spawn_or_asset_allocation() {
        let base = fixture(&[track(0, &[(0, 2), (7, 5)])]);
        for failure in 0..7 {
            let mut f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
            match failure {
                0 => {
                    f.textures.retain(|t| t.source != "synthetic/shared.blp");
                }
                1 => {
                    f.runtime.textures[5].path = "MissingFuture.blp".into();
                }
                2 => {
                    f.runtime.textures[5].path.clear();
                }
                3 => {
                    f.runtime.textures[5].flags = 4;
                }
                4 => {
                    f.textures[1].width = 0;
                }
                5 => {
                    f.textures[1].rgba.pop();
                }
                6 => {
                    let mut bad = f.textures[1].clone();
                    bad.source = "SYNTHETIC\\SHARED.BLP".into();
                    bad.rgba[0] ^= 1;
                    f.textures.push(bad);
                }
                _ => unreachable!(),
            }
            let m = pcx_mdl::Mdlx::parse(&f.bytes).unwrap();
            let selection = texture_selection(&f.runtime, [100, 110], "synthetic").unwrap();
            let opacity =
                pcx_gfx::mdx_opacity::OpacityPlan::checked(&f.runtime, [100, 110]).unwrap();
            let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
                &f.runtime,
                [100, 110],
                "synthetic",
            )
            .unwrap();
            assert!(
                preflight_geosets(
                    &GeosetSource {
                        m: &m,
                        bytes: &f.bytes,
                        source: "synthetic",
                        model: &f.model,
                        textures: &f.textures,
                        runtime: &f.runtime,
                        selection: &selection,
                        uv_translation: &uv,
                        native_cutout_reference: None,
                        material_layers: None,
                        culls_back_faces: false,
                    },
                    &opacity,
                    100
                )
                .is_err()
            );
            let mut spawned = spawn(&f);
            let error = spawned.result.err().expect("bad dependency admitted");
            assert!(matches!(error, SceneError::TextureImage { .. }), "{error}");
            assert_eq!(rendered_entities(&mut spawned.world), 0);
            assert!(spawned.materials.is_empty());
            assert!(spawned.meshes.is_empty());
            assert!(spawned.images.is_empty());
        }
        let mut equal = base.textures.clone();
        equal.push(equal[1].clone());
        assert!(
            spawn_parts(
                "synthetic",
                &base.runtime,
                &base.bytes,
                &base.model,
                &equal,
                [100, 117]
            )
            .result
            .is_ok()
        );
    }

    #[test]
    fn failed_update_is_atomic_and_selector_errors_keep_source_context() {
        let f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
        let spawned = spawn(&f);
        let mut g = spawned.result.unwrap();
        let mut materials = spawned.materials;
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic").unwrap();
        let first = g.bound[0].2.clone();
        let before = materials
            .get(&first)
            .unwrap()
            .base
            .base_color_texture
            .clone();
        materials.remove(&g.bound[1].2);
        let mut app = event_app(materials);
        assert!(
            apply_texture_selection(
                &selection,
                &mut g.textures,
                103,
                7,
                &mut app.world_mut().resource_mut()
            )
            .is_err()
        );
        assert_eq!(
            app.world()
                .resource::<Assets<MenuMaterial>>()
                .get(&first)
                .unwrap()
                .base
                .base_color_texture,
            before
        );
        assert_eq!(g.textures.materials[0].last_texture, 2);
        assert!(
            material_events(&mut app)
                .iter()
                .all(|e| !matches!(e, AssetEvent::Modified { .. }))
        );
        let bad = fixture(&[track(0, &[(1, 2), (1, 5)])]);
        let error = texture_selection(&bad.runtime, [100, 117], "source-qualified-model")
            .err()
            .unwrap();
        let SceneError::TextureSelection { source_name, error } = error else {
            panic!("lost typed selector failure")
        };
        assert_eq!(source_name, "source-qualified-model");
        assert!(error.reason.contains("duplicate"));
        assert_eq!(
            elapsed_millis("clock", std::time::Duration::from_millis(u64::MAX)).unwrap(),
            u64::MAX
        );
        assert!(matches!(
            elapsed_millis("clock", std::time::Duration::MAX),
            Err(SceneError::Clock { .. })
        ));
        let mut elapsed = std::time::Duration::from_millis(u64::MAX);
        let before = elapsed;
        assert!(
            advance_elapsed("clock", &mut elapsed, std::time::Duration::from_millis(1)).is_err()
        );
        assert_eq!(elapsed, before, "refused clock changed elapsed");
    }

    #[test]
    fn local_selection_uses_selected_clip_and_static_when_no_keys_apply() {
        let f = fixture(&[track(NO_ID, &[(3, 2), (107, 5), (120, 2)])]);
        let spawned = spawn(&f);
        let g = spawned.result.unwrap();
        assert_eq!(g.textures.materials[0].last_texture, 5);
        let selection = texture_selection(&f.runtime, [200, 217], "synthetic").unwrap();
        assert_eq!(selection.sample(0, 205, u64::MAX), Some(1));
    }
    #[test]
    fn background_system_uses_elapsed_across_the_local_clip_wrap() {
        use bevy::ecs::system::RunSystemOnce;
        let f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
        let mut spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let selection = texture_selection(&f.runtime, [100, 117], "background").unwrap();
        let mut time = Time::<Real>::default();
        time.advance_by(std::time::Duration::from_millis(20));
        spawned.world.insert_resource(time);
        spawned.world.insert_resource(spawned.meshes);
        spawned.world.insert_resource(spawned.materials);
        spawned
            .world
            .insert_resource(Assets::<ParticleMaterial>::default());
        spawned.world.insert_resource(MainMenuScene {
            model: Some(f.model),
            texture_selection: Some(selection),
            texture_bindings: geosets.textures,
            interval_start: 100,
            duration_ms: 17,
            ..default()
        });
        spawned.world.run_system_once(advance).unwrap();
        let scene = spawned.world.resource::<MainMenuScene>();
        assert_eq!(scene.elapsed.as_millis(), 20);
        assert_eq!(scene.time_ms, 3.0);
        assert_eq!(scene.texture_bindings.materials[0].last_texture, 5);
        assert_eq!(
            spawned
                .world
                .resource::<Assets<MenuMaterial>>()
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .base_color_texture
                .as_ref(),
            Some(&scene.texture_bindings.images[&5]),
        );
    }

    #[test]
    fn absent_or_zero_length_local_clip_keeps_global_textures_advancing() {
        use bevy::ecs::system::RunSystemOnce;
        for interval_start in [0, 100] {
            let f = fixture(&[track(0, &[(0, 2), (7, 5)])]);
            let mut spawned = spawn_parts(
                "background",
                &f.runtime,
                &f.bytes,
                &f.model,
                &f.textures,
                [interval_start, interval_start],
            );
            let geosets = spawned.result.unwrap();
            let selection =
                texture_selection(&f.runtime, [interval_start, interval_start], "background")
                    .unwrap();
            let mut time = Time::<Real>::default();
            time.advance_by(std::time::Duration::from_millis(7));
            spawned.world.insert_resource(time);
            spawned.world.insert_resource(spawned.meshes);
            spawned.world.insert_resource(spawned.materials);
            spawned
                .world
                .insert_resource(Assets::<ParticleMaterial>::default());
            spawned.world.insert_resource(MainMenuScene {
                model: Some(f.model),
                texture_selection: Some(selection),
                texture_bindings: geosets.textures,
                interval_start,
                duration_ms: 0,
                ..default()
            });
            spawned.world.run_system_once(advance).unwrap();
            let scene = spawned.world.resource::<MainMenuScene>();
            assert_eq!(scene.elapsed.as_millis(), 7);
            assert_eq!(scene.time_ms, 0.0);
            assert_eq!(scene.interval_start + scene.time_ms as u32, interval_start);
            assert_eq!(scene.texture_bindings.materials[0].last_texture, 5);
            assert_eq!(
                spawned
                    .world
                    .resource::<Assets<MenuMaterial>>()
                    .get(&geosets.bound[0].2)
                    .unwrap()
                    .base
                    .base_color_texture
                    .as_ref(),
                Some(&scene.texture_bindings.images[&5]),
            );
        }
    }

    #[test]
    fn panel_phase_changes_keep_the_independent_global_clock() {
        let mut f = fixture(&[track(NO_ID, &[(105, 2), (205, 5)])]);
        f.runtime.materials[1].layers[0].texture_tracks = vec![track(0, &[(0, 2), (7, 5)])];
        let birth = texture_selection(&f.runtime, [100, 110], "panel").unwrap();
        let stand = texture_selection(&f.runtime, [200, 217], "panel").unwrap();
        let timeline = crate::menu_sprites::Timeline {
            birth: [100, 110],
            stand: [200, 217],
            stand_loops: true,
        };
        let spawned = spawn_parts(
            "synthetic",
            &f.runtime,
            &f.bytes,
            &f.model,
            &f.textures,
            [100, 110],
        );
        let mut g = spawned.result.unwrap();
        let mut materials = spawned.materials;
        let mut elapsed = std::time::Duration::ZERO;
        assert_eq!(
            advance_elapsed("panel", &mut elapsed, std::time::Duration::from_millis(6)).unwrap(),
            6
        );
        let selected = timeline.texture_selection(elapsed.as_secs_f64() * 1000., &birth, &stand);
        apply_texture_selection(selected, &mut g.textures, 106, 6, &mut materials).unwrap();
        assert_eq!(g.textures.materials[0].last_texture, 2);
        let ms =
            advance_elapsed("panel", &mut elapsed, std::time::Duration::from_millis(11)).unwrap();
        let selected = timeline.texture_selection(elapsed.as_secs_f64() * 1000., &birth, &stand);
        apply_texture_selection(selected, &mut g.textures, 207, ms, &mut materials).unwrap();
        assert_eq!(
            g.textures.materials[0].last_texture, 5,
            "Stand did not choose its local keys"
        );
        assert_eq!(
            g.textures.materials[1].last_texture, 2,
            "global clock reset at Birth/Stand"
        );
        assert_ne!(
            selected.sample(1, 207, ms),
            selected.sample(1, 207, ms - 10)
        );
    }

    fn uv_track(global: u32, keys: &[(u32, [f32; 3])]) -> pcx_mdl::KeyTrack {
        let raw = keys
            .iter()
            .flat_map(|&(frame, value)| {
                frame
                    .to_le_bytes()
                    .into_iter()
                    .chain(value.into_iter().flat_map(f32::to_le_bytes))
            })
            .collect();
        pcx_mdl::KeyTrack {
            magic: *b"KTAT",
            count: keys.len() as u32,
            interpolation: Interpolation::Linear,
            global_seq_id: global,
            width: 3,
            stride: 16,
            raw,
        }
    }

    fn uv_fixture() -> Fixture {
        uv_fixture_with_mode(2)
    }

    fn uv_fixture_with_mode(mode: u32) -> Fixture {
        let mut f = fixture_with_materials(vec![
            material_with_flags(1, &[track(0, &[(0, 2), (7, 5)])], mode, 1),
            material(7, &[]),
        ]);
        f.runtime.texture_animations = vec![pcx_mdl::TextureAnim {
            offset: 0,
            len: 4,
            tracks: vec![uv_track(0, &[(0, [2., 4., 99.]), (12, [14., 28., -99.])])],
        }];
        f.runtime.materials[0].layers[0].properties.texture_anim_id = 0;
        f
    }

    #[test]
    fn uv_spawner_refuses_a_missing_initial_sample_before_model_writes() {
        let f = uv_fixture();
        let mut empty = fixture(&[]).runtime;
        empty.geosets.clear();
        empty.uv_set_counts.clear();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &empty,
            [100, 117],
            "empty-plan",
        )
        .unwrap();
        let selection = texture_selection(&f.runtime, [100, 117], "synthetic-uv").unwrap();
        let opacity = pcx_gfx::mdx_opacity::OpacityPlan::checked(&f.runtime, [100, 117]).unwrap();
        let model = pcx_mdl::Mdlx::parse(&f.bytes).unwrap();
        let mut world = World::new();
        let mut queue = CommandQueue::default();
        let mut meshes = Assets::default();
        let mut materials = Assets::default();
        let mut images = Assets::default();
        let error = spawn_geosets(
            &mut Commands::new(&mut queue, &world),
            GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            GeosetSource {
                m: &model,
                bytes: &f.bytes,
                source: "initial-uv-source",
                model: &f.model,
                textures: &f.textures,
                runtime: &f.runtime,
                selection: &selection,
                uv_translation: &uv,
                native_cutout_reference: None,
                material_layers: None,
                culls_back_faces: false,
            },
            &opacity,
            100,
            &mut SceneInfo::default(),
            Transform::default(),
        )
        .err()
        .expect("missing initial UV sample admitted");
        queue.apply(&mut world);
        assert!(
            error
                .to_string()
                .contains("initial-uv-source geoset 0 material 0 layer 0")
        );
        assert_eq!(rendered_entities(&mut world), 0);
        assert!(meshes.is_empty());
        assert!(materials.is_empty());
        assert!(images.is_empty());
    }

    #[test]
    fn uv_binding_is_absolute_changed_only_and_preserves_other_material_state() {
        let f = uv_fixture_with_mode(3);
        let spawned = spawn(&f);
        let mut geosets = spawned.result.unwrap();
        let handle = geosets.bound[0].2.clone();
        let other = geosets.bound[1].2.clone();
        let initial = spawned.materials.get(&handle).unwrap().clone();
        assert_eq!(initial.base.uv_transform.translation, Vec2::new(2., 4.));
        assert_eq!(
            initial.base.uv_transform.matrix2,
            bevy::math::Mat2::IDENTITY
        );
        let sampler = spawned
            .images
            .get(&geosets.textures.images[&2])
            .unwrap()
            .sampler
            .clone();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "synthetic-uv",
        )
        .unwrap();
        let mut app = event_app(spawned.materials);
        for (elapsed, expected, changed) in [
            (0, Vec2::new(2., 4.), false),
            (6, Vec2::new(8., 16.), true),
            (6, Vec2::new(8., 16.), false),
            (12, Vec2::new(14., 28.), true),
            (13, Vec2::new(2., 4.), true),
            (13, Vec2::new(2., 4.), false),
        ] {
            apply_uv_translation(
                &uv,
                &geosets.textures,
                103,
                elapsed,
                &mut app.world_mut().resource_mut(),
            )
            .unwrap();
            let events = material_events(&mut app);
            let modified: Vec<_> = events
                .iter()
                .filter(|event| matches!(event, AssetEvent::Modified { .. }))
                .collect();
            assert_eq!(modified.len(), usize::from(changed), "elapsed={elapsed}");
            if changed {
                assert!(modified[0].is_modified(handle.id()));
            }
            let materials = app.world().resource::<Assets<MenuMaterial>>();
            let actual = materials.get(&handle).unwrap();
            assert_eq!(actual.base.uv_transform.translation, expected);
            assert_eq!(
                actual
                    .base
                    .uv_transform
                    .transform_point2(Vec2::new(0.25, 0.75)),
                Vec2::new(0.25, 0.75) + expected
            );
            assert_eq!(actual.base.uv_transform.matrix2, bevy::math::Mat2::IDENTITY);
            assert_eq!(
                actual.base.base_color_texture,
                initial.base.base_color_texture
            );
            assert_eq!(actual.base.base_color, initial.base.base_color);
            assert_eq!(actual.base.alpha_mode, initial.base.alpha_mode);
            assert_eq!(
                crate::menu_material::MenuBlendKey::from(&actual.extension),
                crate::menu_material::MenuBlendKey::from(&initial.extension)
            );
            assert_eq!(actual.base.unlit, initial.base.unlit);
            assert_eq!(actual.base.cull_mode, initial.base.cull_mode);
            assert_eq!(
                actual.base.perceptual_roughness,
                initial.base.perceptual_roughness
            );
            assert_eq!(
                materials.get(&other).unwrap().base.uv_transform,
                bevy::math::Affine2::IDENTITY
            );
            assert_eq!(geosets.textures.materials[0].last_texture, 2);
        }
        let texture = texture_selection(&f.runtime, [100, 117], "synthetic-uv").unwrap();
        apply_texture_selection(
            &texture,
            &mut geosets.textures,
            103,
            7,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap();
        let current = app
            .world()
            .resource::<Assets<MenuMaterial>>()
            .get(&handle)
            .unwrap();
        assert_eq!(geosets.textures.materials[0].last_texture, 5);
        assert_eq!(current.base.uv_transform.translation, Vec2::new(2., 4.));
        assert_eq!(
            spawned
                .images
                .get(&geosets.textures.images[&2])
                .unwrap()
                .sampler,
            sampler
        );
    }

    #[test]
    fn uv_binding_failure_is_atomic_and_recovers_when_the_target_returns() {
        let f = uv_fixture();
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let first = geosets.bound[0].2.clone();
        let second = geosets.bound[1].2.clone();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "synthetic-uv",
        )
        .unwrap();
        let mut materials = spawned.materials;
        let replacement = materials.remove(&second).unwrap();
        let before = materials.get(&first).unwrap().base.uv_transform;
        let mut app = event_app(materials);
        let error = apply_uv_translation(
            &uv,
            &geosets.textures,
            103,
            6,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("geoset 1 material 1 layer 0"));
        assert_eq!(
            app.world()
                .resource::<Assets<MenuMaterial>>()
                .get(&first)
                .unwrap()
                .base
                .uv_transform,
            before
        );
        assert!(
            material_events(&mut app)
                .iter()
                .all(|event| !matches!(event, AssetEvent::Modified { .. }))
        );
        app.world_mut()
            .resource_mut::<Assets<MenuMaterial>>()
            .insert(second.id(), replacement)
            .unwrap();
        material_events(&mut app);
        apply_uv_translation(
            &uv,
            &geosets.textures,
            103,
            6,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap();
        assert_eq!(
            app.world()
                .resource::<Assets<MenuMaterial>>()
                .get(&first)
                .unwrap()
                .base
                .uv_transform
                .translation,
            Vec2::new(8., 16.)
        );
    }

    #[test]
    fn uv_sample_failure_refuses_before_any_material_write() {
        let mut f = uv_fixture();
        f.runtime.texture_animations.push(pcx_mdl::TextureAnim {
            offset: 0,
            len: 4,
            tracks: vec![uv_track(0, &[(0, [f32::MAX; 3]), (12, [-f32::MAX; 3])])],
        });
        f.runtime.materials[1].layers[0].properties.texture_anim_id = 1;
        let spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let first = geosets.bound[0].2.clone();
        let before = spawned.materials.get(&first).unwrap().base.uv_transform;
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "synthetic-overflow",
        )
        .unwrap();
        let mut app = event_app(spawned.materials);
        let error = apply_uv_translation(
            &uv,
            &geosets.textures,
            103,
            6,
            &mut app.world_mut().resource_mut(),
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("synthetic-overflow geoset 1 material 1 layer 0 TXAN 1")
        );
        assert_eq!(
            app.world()
                .resource::<Assets<MenuMaterial>>()
                .get(&first)
                .unwrap()
                .base
                .uv_transform,
            before
        );
        assert!(
            material_events(&mut app)
                .iter()
                .all(|event| !matches!(event, AssetEvent::Modified { .. }))
        );
    }

    #[test]
    fn uv_panel_phase_selection_preserves_the_continuous_global_clock() {
        let mut f = uv_fixture();
        f.runtime.texture_animations[0].tracks = vec![uv_track(
            NO_ID,
            &[(105, [2., 4., 0.]), (205, [8., 16., 0.])],
        )];
        f.runtime.texture_animations.push(pcx_mdl::TextureAnim {
            offset: 0,
            len: 4,
            tracks: vec![uv_track(0, &[(0, [2., 4., 0.]), (12, [14., 28., 0.])])],
        });
        f.runtime.materials[1].layers[0].properties.texture_anim_id = 1;
        let birth = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 110],
            "panel",
        )
        .unwrap();
        let stand = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [200, 217],
            "panel",
        )
        .unwrap();
        let timeline = crate::menu_sprites::Timeline {
            birth: [100, 110],
            stand: [200, 217],
            stand_loops: true,
        };
        let spawned = spawn_parts(
            "panel",
            &f.runtime,
            &f.bytes,
            &f.model,
            &f.textures,
            [100, 110],
        );
        let geosets = spawned.result.unwrap();
        let mut materials = spawned.materials;
        let mut elapsed = std::time::Duration::ZERO;
        let ms =
            advance_elapsed("panel", &mut elapsed, std::time::Duration::from_millis(6)).unwrap();
        apply_uv_translation(
            timeline.uv_translation(elapsed.as_secs_f64() * 1000., &birth, &stand),
            &geosets.textures,
            106,
            ms,
            &mut materials,
        )
        .unwrap();
        assert_eq!(
            materials
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .uv_transform
                .translation,
            Vec2::new(2., 4.)
        );
        let ms =
            advance_elapsed("panel", &mut elapsed, std::time::Duration::from_millis(11)).unwrap();
        apply_uv_translation(
            timeline.uv_translation(elapsed.as_secs_f64() * 1000., &birth, &stand),
            &geosets.textures,
            207,
            ms,
            &mut materials,
        )
        .unwrap();
        assert_eq!(
            materials
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .uv_transform
                .translation,
            Vec2::new(8., 16.)
        );
        assert_eq!(
            materials
                .get(&geosets.bound[1].2)
                .unwrap()
                .base
                .uv_transform
                .translation,
            Vec2::new(6., 12.)
        );
    }

    #[test]
    fn background_uv_system_uses_elapsed_across_the_local_clip_wrap() {
        use bevy::ecs::system::RunSystemOnce;
        let f = uv_fixture();
        let mut spawned = spawn(&f);
        let geosets = spawned.result.unwrap();
        let uv_translation = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &f.runtime,
            [100, 117],
            "background",
        )
        .unwrap();
        let mut time = Time::<Real>::default();
        time.advance_by(std::time::Duration::from_millis(20));
        spawned.world.insert_resource(time);
        spawned.world.insert_resource(spawned.meshes);
        spawned.world.insert_resource(spawned.materials);
        spawned
            .world
            .insert_resource(Assets::<ParticleMaterial>::default());
        spawned.world.insert_resource(MainMenuScene {
            model: Some(f.model),
            uv_translation: Some(uv_translation),
            texture_bindings: geosets.textures,
            interval_start: 100,
            duration_ms: 17,
            ..default()
        });
        spawned.world.run_system_once(advance).unwrap();
        let scene = spawned.world.resource::<MainMenuScene>();
        assert_eq!(scene.elapsed.as_millis(), 20);
        assert_eq!(scene.time_ms, 3.0);
        assert_eq!(
            spawned
                .world
                .resource::<Assets<MenuMaterial>>()
                .get(&geosets.bound[0].2)
                .unwrap()
                .base
                .uv_transform
                .translation,
            Vec2::new(9., 18.)
        );
    }

    #[test]
    #[ignore = "requires explicit retained fixture manifest with source-qualified local members"]
    fn retained_first_layer_handles_follow_authored_global_boundaries() {
        let manifest = std::env::var("PEACECRAFT3_TEXTURE_BINDING_FIXTURE")
            .expect("set explicit fixture manifest");
        let rows = std::fs::read_to_string(manifest).unwrap();
        let rows: Vec<_> = rows
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
            .collect();
        let norm = |path: &str| path.replace('\\', "/").to_ascii_lowercase();
        let mut animated_channels = 0;
        for model_row in rows.iter().filter(|r| r[0] == "M") {
            let source = model_row[1];
            let raw = std::fs::read(model_row[2]).unwrap();
            let runtime = RuntimePlan::parse(&raw).unwrap();
            let original_materials = runtime.materials.clone();
            let model = pcx_gfx::load_model(&raw, source).unwrap();
            let mdl = pcx_mdl::Mdlx::parse(&raw).unwrap();
            let clips = mdl.sequences(&raw).unwrap();
            let clip = clips
                .iter()
                .find(|c| c.name == "Stand" && !c.non_looping)
                .or_else(|| clips.first())
                .expect("model has a source clip");
            let interval = [clip.interval_start, clip.interval_end];
            let selection = texture_selection(&runtime, interval, source).unwrap();
            let ids: std::collections::BTreeSet<_> = runtime
                .geosets
                .iter()
                .flat_map(|g| {
                    let l = &runtime.materials[g.material_id].layers[0];
                    std::iter::once(l.properties.texture_id).chain(
                        l.texture_tracks
                            .iter()
                            .flat_map(|t| t.keys.iter().map(|&(_, id)| id)),
                    )
                })
                .collect();
            let textures: Vec<_> = ids
                .iter()
                .map(|&id| {
                    let path = &runtime.textures[id as usize].path;
                    let row = rows
                        .iter()
                        .find(|r| r[0] == "T" && norm(r[1]) == norm(path))
                        .expect("manifest has required canonical texture");
                    pcx_gfx::load_image(&std::fs::read(row[2]).unwrap(), path).unwrap()
                })
                .collect();
            let mut spawned = spawn_parts(source, &runtime, &raw, &model, &textures, interval);
            let mut geosets = spawned.result.unwrap();
            let mut materials = spawned.materials;
            assert_eq!(rendered_entities(&mut spawned.world), model.meshes.len());
            for binding in &runtime.geosets {
                let layer = &runtime.materials[binding.material_id].layers[0];
                for track in &layer.texture_tracks {
                    if track.global_seq_id == NO_ID || track.keys.is_empty() {
                        continue;
                    }
                    animated_channels += 1;
                    let duration =
                        u64::from(runtime.global_sequences[track.global_seq_id as usize]);
                    let mut ticks = std::collections::BTreeSet::from([
                        0,
                        duration - 1,
                        duration,
                        duration + 1,
                        u64::MAX,
                    ]);
                    for &(key, _) in &track.keys {
                        let key = u64::try_from(key).unwrap();
                        ticks.insert(key);
                        ticks.insert(key.saturating_sub(1));
                        ticks.insert(key + 1);
                        ticks.insert(duration + key);
                    }
                    for elapsed in ticks {
                        apply_texture_selection(
                            &selection,
                            &mut geosets.textures,
                            interval[0],
                            elapsed,
                            &mut materials,
                        )
                        .unwrap();
                        let at = (elapsed % duration) as i64;
                        let expected = track
                            .keys
                            .iter()
                            .rev()
                            .find(|&&(time, _)| i64::from(time) <= at)
                            .or_else(|| track.keys.first())
                            .unwrap()
                            .1;
                        let bound = geosets
                            .textures
                            .materials
                            .iter()
                            .find(|b| b.geoset == binding.geoset_id)
                            .unwrap();
                        assert_eq!(
                            bound.last_texture, expected,
                            "{source} GEOS {} elapsed {elapsed}",
                            binding.geoset_id
                        );
                        assert_eq!(
                            materials
                                .get(&bound.material)
                                .unwrap()
                                .base
                                .base_color_texture
                                .as_ref(),
                            Some(&geosets.textures.images[&expected])
                        );
                    }
                    println!(
                        "source={source} geoset={} material={} source_keys={} global_duration={duration} initial_static_id={} actual_first_id={}",
                        binding.geoset_id,
                        binding.material_id,
                        track.keys.len(),
                        layer.properties.texture_id,
                        selection.sample(binding.geoset_id, interval[0], 0).unwrap()
                    );
                }
            }
            assert_eq!(
                runtime.materials, original_materials,
                "source tracks mutated"
            );
            println!(
                "source={source} geosets={} required_texs_ids={}",
                model.meshes.len(),
                ids.len()
            );
        }
        assert!(
            animated_channels > 0,
            "fixture did not exercise an authored global selection channel"
        );
    }
    #[test]
    fn particle_union_reuses_geometry_kmtf_images_and_keeps_sampler_ownership() {
        let mut fixture = fixture(&[track(NO_ID, &[(0, 2), (500, 5)])]);
        fixture.textures.push(pcx_gfx::LoadedTexture {
            mipmaps: Vec::new(),
            width: 1,
            height: 1,
            rgba: vec![17, 71, 139, 43],
            source: "Unused.blp".into(),
        });
        let (particle_bytes, _) = super::particle_tests::synthetic(|_, _| {});
        let particles = pcx_mdl::Mdlx::parse(&particle_bytes).unwrap();
        fixture.runtime.joints = pcx_gfx::mdx_runtime::JointPlan::checked(
            &[],
            &[],
            &particles.pivots(&particle_bytes).unwrap(),
        )
        .unwrap();
        let mut texs = Vec::new();
        for texture in &fixture.runtime.textures {
            let mut record = vec![0; pcx_mdl::TEXTURE_SIZE];
            record[4..4 + texture.path.len()].copy_from_slice(texture.path.as_bytes());
            record[264..268].copy_from_slice(&texture.flags.to_le_bytes());
            texs.extend(record);
        }
        super::particle_tests::chunk(&mut fixture.bytes, b"TEXS", &texs);
        for tag in [b"PIVT", b"PRE2"] {
            super::particle_tests::chunk(
                &mut fixture.bytes,
                tag,
                particles.payload(&particle_bytes, tag).unwrap(),
            );
        }
        let mut sequence = vec![0; pcx_mdl::SEQUENCE_SIZE];
        sequence[..5].copy_from_slice(b"Stand");
        sequence[84..88].copy_from_slice(&1000_u32.to_le_bytes());
        super::particle_tests::chunk(&mut fixture.bytes, b"SEQS", &sequence);
        let model = pcx_mdl::Mdlx::parse(&fixture.bytes).unwrap();
        let particles::Admission::Ready(prepared) = particles::prepare(
            "synthetic union",
            &model,
            &fixture.bytes,
            &fixture.runtime,
            &fixture.textures,
            Some((
                pcx_gfx::mdx_particles::Clip {
                    interval: [0, 1000],
                    looping: true,
                },
                None,
            )),
            Some(&crate::menu_lighting::tests::parameters()),
        )
        .unwrap() else {
            panic!("admission")
        };
        let opacity =
            pcx_gfx::mdx_opacity::OpacityPlan::checked(&fixture.runtime, [0, 1000]).unwrap();
        let selection = texture_selection(&fixture.runtime, [0, 1000], "synthetic union").unwrap();
        let uv = pcx_gfx::mdx_uv_translation::UvTranslationPlan::from_runtime(
            &fixture.runtime,
            [0, 1000],
            "synthetic union",
        )
        .unwrap();
        let mut world = World::new();
        let mut meshes = Assets::default();
        let mut materials = Assets::default();
        let mut images = Assets::default();
        let mut geosets = spawn_geosets(
            &mut world.commands(),
            GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            GeosetSource {
                m: &model,
                bytes: &fixture.bytes,
                source: "synthetic union",
                model: &fixture.model,
                textures: &fixture.textures,
                runtime: &fixture.runtime,
                selection: &selection,
                uv_translation: &uv,
                native_cutout_reference: None,
                material_layers: None,
                culls_back_faces: false,
            },
            &opacity,
            0,
            &mut SceneInfo::default(),
            MainMenuSceneEntity,
        )
        .unwrap();
        let old = geosets.textures.images.clone();
        assert_eq!(images.len(), 4);
        let camera = world.spawn(Camera3d::default()).id();
        let (_, order) = (*prepared).spawn(
            &mut world.commands(),
            particles::ParticleAssets {
                meshes: &mut meshes,
                materials: &mut Assets::<ParticleMaterial>::default(),
                images: &mut images,
            },
            &mut geosets.textures,
            camera,
            &geosets.bound,
            &fixture.runtime,
        );
        world.flush();
        assert_eq!(images.len(), 5);
        for (id, handle) in old {
            assert_eq!(geosets.textures.images[&id], handle);
        }
        assert_ne!(geosets.textures.images[&2], geosets.textures.images[&5]);
        assert_eq!(order.orders.len(), fixture.model.meshes.len() + 3);
        for (id, entity, _) in &geosets.bound {
            assert_eq!(
                order.orders[&bevy::render::sync_world::MainEntity::from(*entity)].priority_plane,
                fixture.runtime.materials[fixture.runtime.geosets[*id].material_id].priority_plane
            );
        }
    }
}

#[cfg(test)]
mod fog_camera_tests {
    use super::*;
    use bevy::{
        core_pipeline::tonemapping::{DebandDither, Tonemapping},
        pbr::{DistanceFog, FogFalloff},
    };

    pub(super) fn empty_scene_with_camera() -> Vec<u8> {
        let mut bytes = b"MDLX".to_vec();
        let mut chunk = |tag: &[u8; 4], payload: &[u8]| {
            bytes.extend(tag);
            bytes.extend(u32::try_from(payload.len()).unwrap().to_le_bytes());
            bytes.extend(payload);
        };
        chunk(b"VERS", &800_u32.to_le_bytes());
        chunk(b"MODL", &vec![0; pcx_mdl::MODL_SIZE]);
        let mut camera = vec![0; 120];
        camera[..4].copy_from_slice(&120_u32.to_le_bytes());
        for (offset, value) in [
            (84, 7_f32),
            (88, 11.0),
            (92, 13.0),
            (96, 0.9),
            (100, 701.0),
            (104, 3.0),
            (108, 2.0),
            (112, 3.0),
            (116, 5.0),
        ] {
            camera[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        chunk(b"CAMS", &camera);
        bytes
    }

    #[test]
    fn original_background_camera_gets_selected_fog_without_changing_ui_camera() {
        let table = crate::menu_skin::SkinTable::parse("[MenuZFog]\nStyle=0,0\nDensity=.17,.29\nStart=13,23\nEnd=73,97\nColor=101,37,59,83,109,43,71,89\n").unwrap();
        let fog = crate::menu_fog::MenuFog::checked(&table, 1).unwrap();
        let mut world = World::new();
        let ui = world.spawn(Camera2d).id();
        let ui_tonemapping = world.get::<Tonemapping>(ui).copied();
        let ui_deband = world.get::<DebandDither>(ui).copied();
        let mut meshes = Assets::default();
        let mut materials = Assets::default();
        let mut images = Assets::default();
        spawn(
            &mut world.commands(),
            GeosetAssets {
                meshes: &mut meshes,
                materials: &mut materials,
                images: &mut images,
            },
            &mut Assets::<ParticleMaterial>::default(),
            "synthetic-background",
            &empty_scene_with_camera(),
            &[],
            (
                fog,
                crate::menu_lighting::tests::parameters(),
                Entrance::Idle,
            ),
        )
        .unwrap();
        world.flush();
        let mut cameras = world.query_filtered::<&DistanceFog, With<MainMenuSceneCamera>>();
        let fog = cameras.single(&world).unwrap();
        assert!(matches!(
            fog.falloff,
            FogFalloff::Linear {
                start: 23.0,
                end: 97.0
            }
        ));
        assert_eq!(
            fog.color.to_linear().to_f32_array(),
            [43u8, 71, 89, 109].map(|v| f32::from(v) / 255.0)
        );
        assert!(world.get::<DistanceFog>(ui).is_none());
        let mut output = world.query_filtered::<Entity, With<MainMenuSceneCamera>>();
        let camera = output.single(&world).unwrap();
        assert_eq!(
            world.get::<Tonemapping>(camera),
            Some(&Tonemapping::None),
            "source menu colors must not acquire a filmic display transform"
        );
        assert_eq!(
            world.get::<DebandDither>(camera),
            Some(&DebandDither::Disabled)
        );
        assert_eq!(world.get::<Tonemapping>(ui).copied(), ui_tonemapping);
        assert_eq!(world.get::<DebandDither>(ui).copied(), ui_deband);
    }
}
