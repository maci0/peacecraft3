//! Executed world-fog boundary and full fog-of-war/black-mask passes on the
//! published campaign ground.
//!
//! Native `[FogOfWar]` color keys come from `Warcraft III.exe` (1.29.2.9231,
//! `0x736540..0x7366f0`): `FoggedTerrain`, `BlackMaskedTerrain`,
//! `BoundaryTerrain`, `FoggedBoundaryTerrain`, `FoggedObject`,
//! `BlackMaskedObject`.
use crate::{
    browser_configuration::SelectedMapSources,
    map_binding::{AssetReceipt, receipt},
    map_ground::{GroundPublication, GroundSupply, WaterPublication},
    map_requests::MapRequests,
    map_script_session::MapScriptSession,
};
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    render::renderer::RenderDevice,
};
use pcx_gfx::{GroundMaterial, WaterMaterial};
use pcx_objects::editor::fog_boundary::BoundaryColor;
use pcx_play::{map_startup_host::MapStartupHost, playercolor_host::VisionState};
use pcx_script::HandleId;
use std::sync::{Arc, Weak};

const PROFILE: &str = "UI\\MiscData.txt";
// Application allocation policy, separate from ground-sheet texture budgets.
const MASK_BYTES: usize = 16 << 20;

/// Source-authored `[FogOfWar]` RGBA colors from `UI\MiscData.txt` (`A,R,G,B` -> `[r,g,b,a]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FogOfWarColors {
    pub fogged_terrain: [u8; 4],
    pub black_masked_terrain: [u8; 4],
    pub boundary_terrain: [u8; 4],
    pub fogged_boundary_terrain: [u8; 4],
    pub fogged_object: [u8; 4],
    pub black_masked_object: [u8; 4],
}

impl FogOfWarColors {
    /// Parse the six `[FogOfWar]` ARGB records from `UI\MiscData.txt` with no
    /// fallback defaults.
    pub fn read(bytes: &[u8], max_bytes: usize) -> Result<Self, String> {
        if bytes.len() > max_bytes {
            return Err(format!("{PROFILE}: fog-of-war profile exceeds byte budget"));
        }
        let text =
            std::str::from_utf8(bytes).map_err(|e| format!("{PROFILE}: invalid UTF-8: {e}"))?;
        let mut in_section = false;
        let mut fogged_terrain = None;
        let mut black_masked_terrain = None;
        let mut boundary_terrain = None;
        let mut fogged_boundary_terrain = None;
        let mut fogged_object = None;
        let mut black_masked_object = None;
        for raw_line in text.lines() {
            let line = raw_line.split("//").next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix('[')
                && let Some(section) = rest.strip_suffix(']')
            {
                in_section = section.trim().eq_ignore_ascii_case("fogofwar");
                continue;
            }
            if !in_section {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let slot = if key.eq_ignore_ascii_case("FoggedTerrain") {
                Some((&mut fogged_terrain, "FoggedTerrain"))
            } else if key.eq_ignore_ascii_case("BlackMaskedTerrain") {
                Some((&mut black_masked_terrain, "BlackMaskedTerrain"))
            } else if key.eq_ignore_ascii_case("BoundaryTerrain") {
                Some((&mut boundary_terrain, "BoundaryTerrain"))
            } else if key.eq_ignore_ascii_case("FoggedBoundaryTerrain") {
                Some((&mut fogged_boundary_terrain, "FoggedBoundaryTerrain"))
            } else if key.eq_ignore_ascii_case("FoggedObject") {
                Some((&mut fogged_object, "FoggedObject"))
            } else if key.eq_ignore_ascii_case("BlackMaskedObject") {
                Some((&mut black_masked_object, "BlackMaskedObject"))
            } else {
                None
            };
            if let Some((target, name)) = slot {
                if target.is_some() {
                    return Err(format!("{PROFILE}: duplicate FogOfWar/{name}"));
                }
                *target = Some(parse_argb(value, name)?);
            }
        }
        let require = |slot: Option<[u8; 4]>, name: &str| {
            slot.ok_or_else(|| format!("{PROFILE}: missing FogOfWar/{name}"))
        };
        Ok(Self {
            fogged_terrain: require(fogged_terrain, "FoggedTerrain")?,
            black_masked_terrain: require(black_masked_terrain, "BlackMaskedTerrain")?,
            boundary_terrain: require(boundary_terrain, "BoundaryTerrain")?,
            fogged_boundary_terrain: require(fogged_boundary_terrain, "FoggedBoundaryTerrain")?,
            fogged_object: require(fogged_object, "FoggedObject")?,
            black_masked_object: require(black_masked_object, "BlackMaskedObject")?,
        })
    }
}

fn parse_argb(raw: &str, name: &str) -> Result<[u8; 4], String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    let [a, r, g, b] = parts.as_slice() else {
        return Err(format!("{PROFILE}: expected ARGB for FogOfWar/{name}"));
    };
    let byte = |v: &str| {
        v.parse::<u8>()
            .map_err(|_| format!("{PROFILE}: invalid FogOfWar/{name} color byte"))
    };
    Ok([byte(r)?, byte(g)?, byte(b)?, byte(a)?])
}

/// Premultiply straight RGBA8 `(r, g, b, a)` into `(r * a, g * a, b * a, a)`
/// so bilinear GPU filtering between transparent and colored fog cells produces
/// no fringe artifacts.
fn premultiply([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let scale = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

#[derive(Resource, Default)]
pub struct BoundaryPublication {
    session: Option<Weak<()>>,
    material: Option<Handle<GroundMaterial>>,
    image: Option<Handle<Image>>,
    attempted: Option<(AssetId<GroundMaterial>, u64, u64)>,
    pub profile_receipt: Option<AssetReceipt>,
    pub last_error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FogKey {
    material: AssetId<GroundMaterial>,
    vision_revision: u64,
    viewer: HandleId,
    fog_enabled: bool,
    mask_enabled: bool,
    boundary: bool,
}

#[derive(Resource, Default)]
pub struct GroundFogOfWar {
    session: Option<Weak<()>>,
    material: Option<Handle<GroundMaterial>>,
    water_material: Option<Handle<WaterMaterial>>,
    image: Option<Handle<Image>>,
    bounds: Option<Vec4>,
    colors: Option<Result<FogOfWarColors, String>>,
    boundary_mask: Option<Result<pcx_tera::boundary::BoundaryMask, String>>,
    last_key: Option<FogKey>,
    pub last_error: Option<String>,
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<BoundaryPublication>()
        .init_resource::<GroundFogOfWar>()
        .add_systems(
            Update,
            (project, project_fog_of_war)
                .after(crate::campaign_presentation::CampaignPresentationSet)
                .after(crate::map_ground::publish_admitted_ground),
        );
}

fn clear(
    state: &mut BoundaryPublication,
    images: &mut Assets<Image>,
    materials: &mut Assets<GroundMaterial>,
) {
    if let Some(mut material) = state.material.take().and_then(|h| materials.get_mut(&h)) {
        material.clear_boundary();
    }
    if let Some(image) = state.image.take() {
        images.remove(image.id());
    }
    state.profile_receipt = None;
    state.attempted = None;
}

fn clear_fog_of_war(
    state: &mut GroundFogOfWar,
    images: &mut Assets<Image>,
    materials: &mut Assets<GroundMaterial>,
    water_materials: &mut Assets<WaterMaterial>,
) {
    if let Some(mut material) = state.material.take().and_then(|h| materials.get_mut(&h)) {
        material.clear_fog_of_war();
    }
    if let Some(mut material) = state
        .water_material
        .take()
        .and_then(|h| water_materials.get_mut(&h))
    {
        material.clear_fog_of_war();
    }
    if let Some(image) = state.image.take() {
        images.remove(image.id());
    }
    state.bounds = None;
    state.last_key = None;
}

fn sync_water_fog(
    state: &mut GroundFogOfWar,
    context: &Arc<pcx_play::map_admission::ParsedMapContext>,
    water: &WaterPublication,
    water_draws: &Query<&MeshMaterial3d<WaterMaterial>>,
    water_materials: &mut Assets<WaterMaterial>,
    rebuilt: bool,
) {
    let wanted = water
        .context
        .as_ref()
        .is_some_and(|w| Arc::ptr_eq(w, context))
        .then_some(water.entity)
        .flatten()
        .and_then(|e| water_draws.get(e).ok())
        .map(|m| m.0.clone());
    let unchanged = !rebuilt
        && state
            .water_material
            .as_ref()
            .zip(wanted.as_ref())
            .is_some_and(|(prev, next)| prev.id() == next.id());
    if unchanged {
        return;
    }
    if let Some(prev) = state.water_material.as_ref()
        && wanted.as_ref().is_none_or(|w| w.id() != prev.id())
        && let Some(mut material) = water_materials.get_mut(prev)
    {
        material.clear_fog_of_war();
    }
    let (Some(texture), Some(bounds), Some(handle)) =
        (state.image.as_ref(), state.bounds, wanted.as_ref())
    else {
        state.water_material = None;
        return;
    };
    if let Some(mut material) = water_materials.get_mut(handle) {
        let _ = material.set_fog_of_war(texture.clone(), bounds);
        state.water_material = Some(handle.clone());
    } else {
        state.water_material = None;
    }
}

#[derive(bevy::ecs::system::SystemParam)]
struct Inputs<'w, 's> {
    ground: Res<'w, GroundPublication>,
    water: Res<'w, WaterPublication>,
    supply: Res<'w, GroundSupply>,
    sources: Res<'w, SelectedMapSources>,
    requests: Res<'w, MapRequests>,
    device: Option<Res<'w, RenderDevice>>,
    draws: Query<'w, 's, &'static MeshMaterial3d<GroundMaterial>>,
    water_draws: Query<'w, 's, &'static MeshMaterial3d<WaterMaterial>>,
}

fn project(
    session: Option<ResMut<MapScriptSession<MapStartupHost>>>,
    input: Inputs,
    mut state: ResMut<BoundaryPublication>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<GroundMaterial>>,
) {
    let Some(mut session) = session else {
        clear(&mut state, &mut images, &mut materials);
        state.session = None;
        return;
    };
    let witness = session.session_witness();
    let same = state
        .session
        .as_ref()
        .zip(witness.as_ref())
        .is_some_and(|(a, b)| Weak::ptr_eq(a, b));
    if !same {
        clear(&mut state, &mut images, &mut materials);
        state.session = witness;
        state.last_error = None;
    }
    if state.session.is_none() {
        return;
    }
    let flag = session
        .host()
        .and_then(|h| h.objects().presentation())
        .and_then(|p| p.world_fog_boundary);
    if flag != Some(true) {
        clear(&mut state, &mut images, &mut materials);
        state.last_error = None;
        return;
    }
    let result = (|| {
        let Some(host) = session.host() else {
            clear(&mut state, &mut images, &mut materials);
            return Err("boundary pass has no active host".into());
        };
        let objects = host.objects();
        let Some(settings) = objects.startup_settings() else {
            clear(&mut state, &mut images, &mut materials);
            return Err("boundary pass needs explicit fog settings".into());
        };
        if settings.fog_enabled || settings.fog_mask_enabled {
            clear(&mut state, &mut images, &mut materials);
            if objects.shared_vision_admitted() {
                // Handled jointly with fog-of-war and black mask by `GroundFogOfWar`.
                return Ok(());
            }
            return Err("boundary-only pass requires fog and mask disabled; full fog-of-war rendering needs admitted shared vision".into());
        }
        let context = session
            .context()
            .ok_or("boundary pass has no script context")?;
        if !input
            .ground
            .context
            .as_ref()
            .is_some_and(|g| Arc::ptr_eq(g, context))
        {
            return Err("boundary pass is waiting for matching ground".to_owned());
        }
        let material = input
            .ground
            .entity
            .and_then(|e| input.draws.get(e).ok())
            .map(|m| m.0.clone())
            .ok_or("boundary pass has no ground material")?;
        if state.material.as_ref() == Some(&material) && state.image.is_some() {
            return Ok(());
        }
        let bindings = input
            .requests
            .bindings
            .as_ref()
            .ok_or("boundary pass has no binding")?;
        if !input
            .requests
            .admission
            .shared_context()
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, context))
            || !input
                .requests
                .published_receipts
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(r, &bindings.receipts))
        {
            return Err("boundary pass source binding differs from published session".into());
        }
        if input.supply.revision != bindings.revision {
            return Err("boundary pass has no matching read budget".into());
        }
        let limit = input
            .supply
            .read_limit
            .ok_or("boundary pass has no profile read budget")?;
        let reader = input
            .sources
            .for_receipts(&bindings.receipts)
            .ok_or("boundary pass has no matching source reader")?;
        let key = (material.id(), bindings.revision, limit);
        if state.attempted == Some(key) {
            return state.last_error.clone().map_or(Ok(()), Err);
        }
        state.attempted = Some(key);
        let asset = reader
            .resolve_bounded(PROFILE, limit)
            .map_err(|e| format!("{PROFILE}: {e}"))?;
        let color = BoundaryColor::read(
            &asset.bytes,
            usize::try_from(limit).map_err(|_| "boundary profile budget overflow")?,
        )?;
        let grid = context.alignment.pathing.raster;
        if input.device.as_ref().is_some_and(|d| {
            grid.width > d.limits().max_texture_dimension_2d
                || grid.height > d.limits().max_texture_dimension_2d
        }) {
            return Err("boundary mask exceeds active texture limits".into());
        }
        let mask = pcx_tera::boundary::BoundaryMask::read(
            &context.terrain,
            grid.width,
            grid.height,
            MASK_BYTES,
        )?;
        let mut image = Image::new(
            Extent3d {
                width: mask.width,
                height: mask.height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            mask.bytes,
            TextureFormat::R8Unorm,
            RenderAssetUsages::default(),
        );
        image.sampler = bevy::image::ImageSampler::linear();
        let (x, y) = context.terrain.origin();
        let [end_x, end_y, _] = pcx_tera::corner_world(
            &context.terrain,
            context.terrain.width(),
            context.terrain.height(),
        )
        .ok_or("missing boundary extent")?;
        let bounds = Vec4::new(x, y, end_x - x, end_y - y);
        if !bounds.is_finite() || bounds.z <= 0.0 || bounds.w <= 0.0 {
            return Err("invalid boundary world extent".into());
        }
        if !materials.contains(material.id()) {
            return Err("boundary material was retired".into());
        }
        clear(&mut state, &mut images, &mut materials);
        let texture = images.add(image);
        materials
            .get_mut(&material)
            .expect("checked boundary material")
            .set_boundary(texture.clone(), bounds, color.0)
            .map_err(str::to_owned)?;
        state.attempted = Some(key);
        state.material = Some(material);
        state.image = Some(texture);
        state.profile_receipt = Some(receipt(&asset));
        Ok::<(), String>(())
    })();
    state.last_error = result.err();
}

fn project_fog_of_war(
    session: Option<ResMut<MapScriptSession<MapStartupHost>>>,
    input: Inputs,
    mut state: ResMut<GroundFogOfWar>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<GroundMaterial>>,
    mut water_materials: ResMut<Assets<WaterMaterial>>,
) {
    let Some(mut session) = session else {
        clear_fog_of_war(
            &mut state,
            &mut images,
            &mut materials,
            &mut water_materials,
        );
        state.session = None;
        state.colors = None;
        state.boundary_mask = None;
        state.last_error = None;
        return;
    };
    let witness = session.session_witness();
    let same = state
        .session
        .as_ref()
        .zip(witness.as_ref())
        .is_some_and(|(a, b)| Weak::ptr_eq(a, b));
    if !same {
        clear_fog_of_war(
            &mut state,
            &mut images,
            &mut materials,
            &mut water_materials,
        );
        state.session = witness;
        state.colors = None;
        state.boundary_mask = None;
        state.last_error = None;
    }
    if state.session.is_none() {
        return;
    }
    let result = (|| -> Result<(), String> {
        let Some(context) = session.context().cloned() else {
            return Ok(());
        };
        if !input
            .ground
            .context
            .as_ref()
            .is_some_and(|g| Arc::ptr_eq(g, &context))
        {
            return Ok(());
        }
        let Some(material) = input
            .ground
            .entity
            .and_then(|e| input.draws.get(e).ok())
            .map(|m| m.0.clone())
        else {
            return Ok(());
        };
        let Some(host) = session.host() else {
            return Ok(());
        };
        let objects = host.objects();
        if !objects.shared_vision_admitted() || objects.vision_readiness().is_err() {
            clear_fog_of_war(
                &mut state,
                &mut images,
                &mut materials,
                &mut water_materials,
            );
            return Ok(());
        }
        let Some(settings) = objects.startup_settings() else {
            clear_fog_of_war(
                &mut state,
                &mut images,
                &mut materials,
                &mut water_materials,
            );
            return Ok(());
        };
        if !settings.fog_enabled && !settings.fog_mask_enabled {
            clear_fog_of_war(
                &mut state,
                &mut images,
                &mut materials,
                &mut water_materials,
            );
            return Ok(());
        }
        let Some(local) = objects.local_player_settings() else {
            return Ok(());
        };
        let Some(vision_revision) = objects.vision_revision() else {
            return Ok(());
        };
        let boundary = objects.presentation().and_then(|p| p.world_fog_boundary) == Some(true);
        let key = FogKey {
            material: material.id(),
            vision_revision,
            viewer: local.identity,
            fog_enabled: settings.fog_enabled,
            mask_enabled: settings.fog_mask_enabled,
            boundary,
        };
        if state.last_key == Some(key) && state.image.is_some() {
            sync_water_fog(
                &mut state,
                &context,
                &input.water,
                &input.water_draws,
                &mut water_materials,
                false,
            );
            return Ok(());
        }
        let Some(bindings) = input.requests.bindings.as_ref() else {
            return Ok(());
        };
        if !input
            .requests
            .admission
            .shared_context()
            .as_ref()
            .is_some_and(|c| Arc::ptr_eq(c, &context))
            || !input
                .requests
                .published_receipts
                .as_ref()
                .is_some_and(|r| Arc::ptr_eq(r, &bindings.receipts))
        {
            return Ok(());
        }
        let Some(limit) = input.supply.read_limit else {
            return Ok(());
        };
        let Some(reader) = input.sources.for_receipts(&bindings.receipts) else {
            return Ok(());
        };
        let colors = state
            .colors
            .get_or_insert_with(|| {
                let asset = reader
                    .resolve_bounded(PROFILE, limit)
                    .map_err(|e| format!("{PROFILE}: {e}"))?;
                let budget =
                    usize::try_from(limit).map_err(|_| "fog-of-war profile budget overflow")?;
                FogOfWarColors::read(&asset.bytes, budget)
            })
            .clone()?;
        let width = context.terrain.width();
        let height = context.terrain.height();
        if width == 0 || height == 0 {
            return Ok(());
        }
        if input.device.as_ref().is_some_and(|d| {
            width > d.limits().max_texture_dimension_2d
                || height > d.limits().max_texture_dimension_2d
        }) {
            return Err("fog-of-war texture exceeds active device limits".into());
        }
        let boundary_mask = if boundary {
            let grid = context.alignment.pathing.raster;
            let mask = state
                .boundary_mask
                .get_or_insert_with(|| {
                    pcx_tera::boundary::BoundaryMask::read(
                        &context.terrain,
                        grid.width,
                        grid.height,
                        MASK_BYTES,
                    )
                    .map_err(|e| e.to_string())
                })
                .as_ref()
                .map_err(Clone::clone)?;
            Some(mask)
        } else {
            None
        };
        let sampler = objects
            .vision_sampler(local.identity)
            .map_err(|e| e.to_string())?;
        let (ox, oy) = context.terrain.origin();
        let [end_x, end_y, _] = pcx_tera::corner_world(&context.terrain, width, height)
            .ok_or("missing fog-of-war terrain extent")?;
        let bounds = Vec4::new(ox, oy, end_x - ox, end_y - oy);
        if !bounds.is_finite() || bounds.z <= 0.0 || bounds.w <= 0.0 {
            return Err("invalid fog-of-war terrain extent".into());
        }
        let pixel_count = usize::try_from(width)
            .ok()
            .and_then(|w| usize::try_from(height).ok()?.checked_mul(w))
            .and_then(|n| n.checked_mul(4))
            .ok_or("fog-of-war texture size overflow")?;
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(pixel_count)
            .map_err(|_| "fog-of-war texture allocation failed")?;
        let visible_clear = [0u8; 4];
        let visible_boundary = premultiply(colors.boundary_terrain);
        let fogged = premultiply(colors.fogged_terrain);
        let fogged_boundary = premultiply(colors.fogged_boundary_terrain);
        let masked = premultiply(colors.black_masked_terrain);
        let cell_w = bounds.z / width as f32;
        let cell_h = bounds.w / height as f32;
        for ty in 0..height {
            let wy = oy + (ty as f32 + 0.5) * cell_h;
            for tx in 0..width {
                let wx = ox + (tx as f32 + 0.5) * cell_w;
                let in_boundary = boundary_mask.is_some_and(|mask| {
                    let bx = (tx as usize * mask.width as usize / width as usize)
                        .min(mask.width.saturating_sub(1) as usize);
                    let by = (ty as usize * mask.height as usize / height as usize)
                        .min(mask.height.saturating_sub(1) as usize);
                    mask.bytes
                        .get(by * mask.width as usize + bx)
                        .copied()
                        .unwrap_or(0)
                        > 0
                });
                let cell = sampler
                    .presented([wx, wy], settings.fog_enabled, settings.fog_mask_enabled)
                    .unwrap_or(VisionState::Masked);
                let pixel = match (cell, in_boundary) {
                    (VisionState::Visible, false) => visible_clear,
                    (VisionState::Visible, true) => visible_boundary,
                    (VisionState::Fogged, false) => fogged,
                    (VisionState::Fogged, true) => fogged_boundary,
                    (VisionState::Masked, _) => masked,
                };
                rgba.extend_from_slice(&pixel);
            }
        }
        if !materials.contains(material.id()) {
            return Err("fog-of-war material was retired".into());
        }
        let mut image = Image::new(
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            rgba,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        image.sampler = bevy::image::ImageSampler::linear();
        if let Some(old) = state.image.take() {
            images.remove(old.id());
        }
        let texture = images.add(image);
        materials
            .get_mut(&material)
            .expect("checked fog-of-war material")
            .set_fog_of_war(texture.clone(), bounds)
            .map_err(str::to_owned)?;
        state.material = Some(material);
        state.image = Some(texture);
        state.bounds = Some(bounds);
        state.last_key = Some(key);
        sync_water_fog(
            &mut state,
            &context,
            &input.water,
            &input.water_draws,
            &mut water_materials,
            true,
        );
        Ok(())
    })();
    state.last_error = result.err();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_of_war_colors_parse_native_argb_keys_and_refuse_missing() {
        let profile = b"[FogOfWar]\n\
            FoggedTerrain=170,16,16,32 // fog\n\
            BlackMaskedTerrain=255,0,0,0\n\
            BoundaryTerrain=230,0,0,0\n\
            FoggedBoundaryTerrain=240,4,8,12\n\
            FoggedObject=255,64,64,96\n\
            BlackMaskedObject=255,0,0,0\n";
        let colors = FogOfWarColors::read(profile, 4096).unwrap();
        assert_eq!(colors.fogged_terrain, [16, 16, 32, 170]);
        assert_eq!(colors.black_masked_terrain, [0, 0, 0, 255]);
        assert_eq!(colors.boundary_terrain, [0, 0, 0, 230]);
        assert_eq!(colors.fogged_boundary_terrain, [4, 8, 12, 240]);
        assert_eq!(colors.fogged_object, [64, 64, 96, 255]);
        assert_eq!(colors.black_masked_object, [0, 0, 0, 255]);
        assert_eq!(premultiply([100, 200, 50, 128]), [50, 100, 25, 128]);
        assert!(FogOfWarColors::read(b"[FogOfWar]\nFoggedTerrain=170,0,0,0\n", 4096).is_err());
        assert!(FogOfWarColors::read(profile, 8).is_err());
    }
}
