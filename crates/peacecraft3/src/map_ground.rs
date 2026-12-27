//! Admitted-map ground draw.
//!
//! [`install`] registers the ground material and a publisher that runs after
//! [`crate::map_requests::MapRequestSet::Deliver`]. The publisher reads the
//! admitted terrain only. It does not start a script VM, and parsed map data
//! is not a playable session.
//!
//! The source reader is [`crate::browser_configuration::SelectedMapSources`]
//! for the admitted binding receipts. Native `replace_selected` and a file drop
//! of a resolver-backed binding publish that pair. A binding that did not retain
//! its resolver, or a refused candidate, leaves the previous reader in place.
//! With no published reader the publisher records
//! [`MapGroundError::MissingSourceReader`] and does not draw.
//! The SLK read limit and retained/transient texture budgets come from
//! [`GroundSupply`]. [`install_with_budget`] supplies a fixed application policy
//! for each delivered binding. Neither entry point chooses archives or tilesets.

use std::sync::{Arc, Weak};

use bevy::prelude::*;
use bevy::render::{render_resource::WgpuLimits, renderer::RenderDevice};
use pcx_gfx::{
    GroundDraw, GroundError, GroundMaterial, GroundMaterialPlugin, GroundMemory, SelectedGroundBlp,
    WaterMaterial, WaterMaterialPlugin, spawn_admitted_ground,
};
use pcx_map::Terrain;
use pcx_play::map_admission::ParsedMapContext;
use pcx_tera::TileCatalog;

use crate::browser_configuration::SelectedMapSources;
use crate::map_binding::{AssetReceipt, BindingReceipts, receipt};
use crate::map_requests::{MapRequestSet, MapRequests};

/// Capability of this renderer: terrain is drawn without gameplay occluder fading.
/// Remove this admission when adding an active pass; script enabling must then
/// be connected to that pass rather than silently accepted here.
#[derive(Resource)]
pub struct NoOcclusionPass;

const TERRAIN_SLK: &str = "TerrainArt\\Terrain.slk";

struct AttemptKey {
    context: Weak<ParsedMapContext>,
    revision: u64,
    read_limit: Option<u64>,
    memory: Option<GroundMemory>,
}

/// Last admitted ground draw. `entity` is absent until a publication succeeds.
#[derive(Resource, Default)]
pub struct GroundPublication {
    attempted: Option<AttemptKey>,
    shadow: Option<Handle<Image>>,
    pub entity: Option<Entity>,
    /// Source context of the mounted draw; a refused replacement keeps it.
    pub context: Option<Arc<ParsedMapContext>>,
    /// Catalog and BLP winners for the mounted draw, excluding their contents.
    pub receipts: Vec<AssetReceipt>,
    pub last_error: Option<MapGroundError>,
    /// Optional source-shadow failure; the independently admitted ground stays drawable.
    pub shadow_error: Option<String>,
}

/// Caller budgets for the admitted binding revision. `Default` sets no limit.
#[derive(Resource, Default, PartialEq, Eq)]
pub struct GroundSupply {
    pub revision: u64,
    pub read_limit: Option<u64>,
    pub memory: Option<GroundMemory>,
}

/// Owned BLP bytes for one terrain slot, in slot order.
#[derive(Debug)]
pub struct SlotBlp {
    pub fourcc: [u8; 4],
    pub source: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MapGroundError {
    #[error("admitted map has no published source reader for its binding receipts")]
    MissingSourceReader,
    #[error("binding revision {binding} has no ground read limit or texture budget")]
    MissingBudgets { binding: u64 },
    #[error("ground budgets are for binding revision {supply}; the admitted revision is {binding}")]
    InputRevision { supply: u64, binding: u64 },
    #[error("{path}: terrain catalog: {detail}")]
    Catalog { path: String, detail: String },
    #[error("terrain slot {fourcc:?} has no Terrain.slk row")]
    MissingCatalog { fourcc: [u8; 4] },
    #[error("{path}: {detail}")]
    Read { path: String, detail: String },
    #[error("ground slot list allocation failed")]
    Allocation,
    #[error(transparent)]
    Ground(#[from] GroundError),
}

/// Registers the ground material and the admitted-map publisher.
pub fn install(app: &mut App) {
    app.add_plugins((GroundMaterialPlugin, WaterMaterialPlugin))
        .insert_resource(NoOcclusionPass);
    register_publisher(app);
    crate::campaign_boundary::install(app);
    // Session-state publications that render alongside ground admission.
    crate::campaign_fog::install(app);
    crate::campaign_preload::install(app);
    crate::campaign_weather::install(app);
}

/// Install ground publication with application budgets that follow map delivery.
/// These bounds do not change the selected terrain or its authored values.
pub fn install_with_budget(app: &mut App, read_limit: u64, memory: GroundMemory) {
    install(app);
    app.add_systems(
        Update,
        (move |requests: Res<MapRequests>, mut supply: ResMut<GroundSupply>| {
            let Some(outcome) = &requests.last_outcome else {
                return;
            };
            let Some(bindings) = &requests.bindings else {
                return;
            };
            if outcome.result.is_ok() && outcome.binding_revision == Some(bindings.revision) {
                supply.set_if_neq(GroundSupply {
                    revision: bindings.revision,
                    read_limit: Some(read_limit),
                    memory: Some(memory),
                });
            }
        })
        .after(MapRequestSet::Deliver)
        .before(publish_admitted_ground),
    );
}

fn register_publisher(app: &mut App) {
    app.init_resource::<GroundPublication>()
        .init_resource::<WaterPublication>()
        .init_resource::<GroundSupply>()
        .init_resource::<Assets<WaterMaterial>>()
        .init_resource::<SelectedMapSources>()
        .add_systems(
            Update,
            (
                publish_admitted_ground,
                publish_admitted_water,
                animate_water_surface.after(publish_admitted_water),
            )
                .after(MapRequestSet::Deliver),
        );
}

/// Last admitted water surface draw. Water quads come from the map's own
/// wet-tile flags and stored levels plus the tileset-selected `Water.slk`
/// row; the texture comes from that row's `texFile`. Dry maps publish no
/// entity rather than a stand-in plane. Shorelines are the wet-tile boundary.
/// Doodad bridge decks use the separately admitted [`BridgeDeckTable`]:
/// trajectories that cross a bridge keep the sampled ground/water surface and
/// report the deck gap through [`BridgeCrossing`] instead of clipping through
/// invented deck heights.
#[derive(Resource, Default)]
pub struct WaterPublication {
    attempted: Option<AttemptKey>,
    pub entity: Option<Entity>,
    pub context: Option<Arc<ParsedMapContext>>,
    pub receipts: Vec<AssetReceipt>,
    pub last_error: Option<MapGroundError>,
    /// Admitted doodad bridge-deck heights, keyed by doodad path. `None`
    /// keeps the prior surface-only behavior: trajectories sample ground/water
    /// and report the bridge gap separately rather than inventing a deck.
    pub decks: Option<BridgeDeckTable>,
}

/// Admitted bridge-deck height table. Entries come from a caller-supplied SLK
/// (for example the tileset-selected doodad table) through caller-supplied
/// column names; no doodad path or height is hard-coded here. Heights are
/// world units above the terrain origin, matching the ground-mesh convention.
#[derive(Clone, Debug, Default, PartialEq)]
#[allow(dead_code)]
pub struct BridgeDeckTable {
    entries: Vec<(String, f32)>,
}

impl BridgeDeckTable {
    /// Read deck heights from SLK `bytes` admitted at `path`. `path_column`
    /// names the doodad-path column and `height_column` names the deck-height
    /// column; both are resolved through the table's own row-1 headers. Rows
    /// with an empty path or a nonfinite height refuse with source context.
    /// `max_entries` bounds allocation before any insert.
    pub fn read(
        bytes: &[u8],
        path: &str,
        path_column: &str,
        height_column: &str,
        max_entries: usize,
    ) -> Result<Self, String> {
        let table = pcx_slq::Table::parse(bytes).map_err(|e| format!("{path}: deck table: {e}"))?;
        if table.column_of(path_column).is_none() {
            return Err(format!("{path}: deck table has no {path_column} column"));
        }
        if table.column_of(height_column).is_none() {
            return Err(format!("{path}: deck table has no {height_column} column"));
        }
        let mut entries = Vec::new();
        for row in table.rows().skip(1) {
            let Some(raw_path) = row.by_name(path_column) else {
                continue;
            };
            let raw_path = raw_path.trim().trim_matches('"');
            if raw_path.is_empty() {
                continue;
            }
            let Some(raw_height) = row.by_name(height_column) else {
                continue;
            };
            let raw_height = raw_height.trim().trim_matches('"');
            if raw_height.is_empty() {
                continue;
            }
            let height: f32 = raw_height
                .parse()
                .map_err(|_| format!("{path}: row {}: invalid {height_column}", row.index()))?;
            if !height.is_finite() {
                return Err(format!(
                    "{path}: row {}: nonfinite {height_column}",
                    row.index()
                ));
            }
            if entries.len() >= max_entries {
                return Err(format!("{path}: deck table exceeds {max_entries} entries"));
            }
            entries.push((raw_path.to_owned(), height));
        }
        Ok(Self { entries })
    }

    pub fn deck_height(&self, doodad_path: &str) -> Option<f32> {
        self.entries
            .iter()
            .find(|(path, _)| path.eq_ignore_ascii_case(doodad_path))
            .map(|(_, height)| *height)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// One movement-segment sample where a bridge deck may cover the surface.
/// `deck` is the admitted deck height when a bridge footprint covers the
/// point; `surface` is the sampled ground/water height. Callers keep the
/// surface for motion and record the gap separately.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)]
pub struct BridgeCrossing {
    pub deck: Option<f32>,
    pub surface: f32,
}

impl BridgeCrossing {
    /// Admitted deck height wins for rendering; the gap stays observable so a
    /// trajectory never silently clips through an invented height.
    pub fn rendered_height(self) -> f32 {
        self.deck.unwrap_or(self.surface)
    }

    pub fn deck_gap(self) -> Option<f32> {
        self.deck.map(|deck| deck - self.surface)
    }
}

fn require_reader(
    sources: &SelectedMapSources,
    receipts: &Arc<BindingReceipts>,
) -> Result<Arc<pcx_assets::Resolver>, MapGroundError> {
    sources
        .for_receipts(receipts)
        .ok_or(MapGroundError::MissingSourceReader)
}

fn require_budget(
    supply: &GroundSupply,
    binding: u64,
) -> Result<(u64, GroundMemory), MapGroundError> {
    if supply.revision != binding {
        return Err(MapGroundError::InputRevision {
            supply: supply.revision,
            binding,
        });
    }
    match (supply.read_limit, supply.memory) {
        (Some(read_limit), Some(memory)) => Ok((read_limit, memory)),
        _ => Err(MapGroundError::MissingBudgets { binding }),
    }
}

type GroundAssets<'w> = (
    ResMut<'w, Assets<Mesh>>,
    ResMut<'w, Assets<Image>>,
    ResMut<'w, Assets<GroundMaterial>>,
);

struct AdmittedAttempt {
    context: Arc<ParsedMapContext>,
    key: AttemptKey,
    read_limit: u64,
    memory: GroundMemory,
    reader: Arc<pcx_assets::Resolver>,
    receipts: Arc<BindingReceipts>,
}

fn admitted_attempt(
    requests: &MapRequests,
    sources: &SelectedMapSources,
    supply: &GroundSupply,
    attempted: &mut Option<AttemptKey>,
    last_error: &mut Option<MapGroundError>,
) -> Option<AdmittedAttempt> {
    let outcome = requests.last_outcome.as_ref()?;
    if outcome.result.is_err() {
        return None;
    }
    let bindings = requests.bindings.as_ref()?;
    let context = requests.admission.shared_context()?;
    if outcome.binding_revision != Some(bindings.revision)
        || outcome.identity.as_ref() != Some(&context.sources.map)
        || context.sources.map.edition != bindings.map_identity.edition
        || context.sources.map.version != bindings.map_identity.version
        || !requests
            .published_receipts
            .as_ref()
            .is_some_and(|receipts| Arc::ptr_eq(receipts, &bindings.receipts))
    {
        return None;
    }
    let key = AttemptKey {
        context: Arc::downgrade(&context),
        revision: bindings.revision,
        read_limit: supply.read_limit,
        memory: supply.memory,
    };
    if attempted.as_ref().is_some_and(|previous| {
        previous.revision == key.revision
            && Weak::ptr_eq(&previous.context, &key.context)
            && previous.read_limit == key.read_limit
            && previous.memory == key.memory
    }) {
        return None;
    }
    let (read_limit, memory) = match require_budget(supply, bindings.revision) {
        Ok(budget) => budget,
        Err(error) => {
            *attempted = None;
            *last_error = Some(error);
            return None;
        }
    };
    let reader = match require_reader(sources, &bindings.receipts) {
        Ok(reader) => reader,
        Err(error) => {
            *last_error = Some(error);
            return None;
        }
    };
    Some(AdmittedAttempt {
        context,
        key,
        read_limit,
        memory,
        reader,
        receipts: Arc::clone(&bindings.receipts),
    })
}

pub(crate) fn publish_admitted_ground(
    mut commands: Commands,
    requests: Res<MapRequests>,
    sources: Res<SelectedMapSources>,
    supply: Res<GroundSupply>,
    mut publication: ResMut<GroundPublication>,
    device: Option<Res<RenderDevice>>,
    mut assets: GroundAssets<'_>,
) {
    let publication = &mut *publication;
    let Some(attempt) = admitted_attempt(
        &requests,
        &sources,
        &supply,
        &mut publication.attempted,
        &mut publication.last_error,
    ) else {
        return;
    };
    let AdmittedAttempt {
        context,
        key,
        read_limit,
        memory,
        reader,
        receipts,
    } = attempt;
    let texture_limits = device.as_ref().map(|device| device.limits());
    let shadow = prepare_shadow(
        &context.terrain,
        reader.as_ref(),
        &receipts,
        read_limit,
        texture_limits.as_ref(),
    );
    let result = prepare_draw(
        &context.terrain,
        reader.as_ref(),
        read_limit,
        memory,
        texture_limits.as_ref(),
        (&mut assets.0, &mut assets.1, &mut assets.2),
    );
    publication.attempted = Some(key);
    match result {
        Ok((draw, receipts)) => {
            let entity = entity_from_draw(&mut commands, &draw);
            replace_entity(&mut commands, publication, entity);
            publication.context = Some(context);
            publication.receipts = receipts;
            publication.last_error = None;
            if let Some(old) = publication.shadow.take() {
                assets.1.remove(old.id());
            }
            match shadow {
                Ok((image, bounds, color, source_receipt)) => {
                    if let Some(mut material) =
                        draw.material.as_ref().and_then(|h| assets.2.get_mut(h))
                    {
                        let image = assets.1.add(image);
                        material
                            .set_shadow(image.clone(), bounds, color)
                            .expect("preflighted shadow bounds");
                        publication.shadow = Some(image);
                        publication.receipts.push(source_receipt);
                    }
                    publication.shadow_error = None;
                }
                Err(error) => publication.shadow_error = Some(error.to_string()),
            }
        }
        Err(error) => {
            publication.last_error = Some(error);
        }
    }
}

// Nine Bevy system params (commands, requests, sources, supply, publication,
// device limits, mesh/image/material assets) exceed the default arity lint;
// grouping them would churn every system call site for no behavior change.
#[allow(clippy::too_many_arguments)]
fn publish_admitted_water(
    mut commands: Commands,
    requests: Res<MapRequests>,
    sources: Res<SelectedMapSources>,
    supply: Res<GroundSupply>,
    mut publication: ResMut<WaterPublication>,
    device: Option<Res<RenderDevice>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<WaterMaterial>>,
) {
    let publication = &mut *publication;
    let Some(attempt) = admitted_attempt(
        &requests,
        &sources,
        &supply,
        &mut publication.attempted,
        &mut publication.last_error,
    ) else {
        return;
    };
    let AdmittedAttempt {
        context,
        key,
        read_limit,
        reader,
        ..
    } = attempt;
    let texture_limits = device.as_ref().map(|device| device.limits());
    publication.attempted = Some(key);
    let draw = prepare_water(
        &context.terrain,
        reader.as_ref(),
        read_limit,
        texture_limits.as_ref(),
        &mut meshes,
        &mut images,
        &mut materials,
    );
    match draw {
        Ok(None) => {
            if let Some(previous) = publication.entity.take() {
                commands.entity(previous).despawn();
            }
            publication.context = Some(context);
            publication.receipts.clear();
            publication.last_error = None;
        }
        Ok(Some((mesh, material, frames, receipts))) => {
            if let Some(previous) = publication.entity.take() {
                commands.entity(previous).despawn();
            }
            let entity = commands
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(material),
                    frames,
                    bevy::camera::visibility::RenderLayers::layer(
                        crate::campaign_camera::RENDER_LAYER,
                    ),
                ))
                .id();
            publication.entity = Some(entity);
            publication.context = Some(context);
            publication.receipts = receipts;
            publication.last_error = None;
        }
        Err(error) => {
            publication.last_error = Some(error);
        }
    }
}

/// Build the admitted water surface, if the map has any wet tile. Returns
/// `Ok(None)` for a dry map. The frames come from the selected `Water.slk`
/// row's `texFile` and `numTex` (see `selected_frame_paths`); frame 0 is the
/// material texture. Its alpha channel is the blend, matching the ground-sheet
/// convention of authored alpha rather than numeric weights.
#[allow(clippy::too_many_arguments)]
/// Prepared water mesh, material, frame clock and per-asset receipts for
/// publication. Factored out so the fallible preparation reads separately from
/// the infallible ECS publication below.
type PreparedWater = Option<(
    Handle<Mesh>,
    Handle<WaterMaterial>,
    WaterFrames,
    Vec<AssetReceipt>,
)>;

/// Two-digit frame index of a `Water.slk` texture sequence. The shipped names
/// use this width, so it is a format invariant rather than row data.
const WATER_FRAME_INDEX_LIMIT: u32 = 100;
/// Extension of the frames named by a row's `texFile`.
const WATER_FRAME_EXTENSION: &str = ".blp";

/// Frame sequence and authored animation clock of the mounted water surface.
/// `tex_rate` is frames per second (`Water.slk` `texRate`, `Warcraft III.exe`
/// `0x74d02f`) and `tex_offset` is the integer frame offset (`0x74d0db`).
#[derive(Component, Clone, Debug)]
pub struct WaterFrames {
    pub frames: Vec<Handle<Image>>,
    pub tex_rate: f32,
    pub tex_offset: i32,
    elapsed: f32,
    current: usize,
}

impl WaterFrames {
    fn new(frames: Vec<Handle<Image>>, tex_rate: f32, tex_offset: i32) -> Self {
        let current = water_frame_index(frames.len(), 0.0, tex_rate, tex_offset);
        Self {
            frames,
            tex_rate,
            tex_offset,
            elapsed: 0.0,
            current,
        }
    }

    fn current_handle(&self) -> Option<Handle<Image>> {
        self.frames.get(self.current).cloned()
    }

    /// Advance the water frame clock by `dt` seconds matching native
    /// `Warcraft III.exe` `0x74d02f..0x74d0db` (`cycle = numTex / texRate`,
    /// `frame = ((elapsed * texRate) as i32 + texOffset) mod numTex`).
    fn advance(&mut self, dt: f32) -> Option<Handle<Image>> {
        if self.frames.len() <= 1 || !(self.tex_rate.is_finite() && self.tex_rate > 0.0) {
            return None;
        }
        if !(dt.is_finite() && dt > 0.0) {
            return None;
        }
        let cycle = (self.frames.len() as f32) / self.tex_rate;
        if !(cycle.is_finite() && cycle > 0.0) {
            return None;
        }
        self.elapsed = (self.elapsed + dt) % cycle;
        let next = water_frame_index(
            self.frames.len(),
            self.elapsed,
            self.tex_rate,
            self.tex_offset,
        );
        if next != self.current {
            self.current = next;
            return self.frames.get(next).cloned();
        }
        None
    }
}

fn water_frame_index(count: usize, elapsed: f32, tex_rate: f32, tex_offset: i32) -> usize {
    if count == 0 {
        return 0;
    }
    let step = if tex_rate.is_finite() && tex_rate > 0.0 {
        (elapsed * tex_rate).floor() as i64
    } else {
        0
    };
    let modulus = count as i64;
    (step + i64::from(tex_offset)).rem_euclid(modulus) as usize
}

fn animate_water_surface(
    time: Option<Res<Time>>,
    mut session: Option<
        ResMut<
            crate::map_script_session::MapScriptSession<pcx_play::map_startup_host::MapStartupHost>,
        >,
    >,
    mut materials: ResMut<Assets<WaterMaterial>>,
    mut query: Query<(&mut WaterFrames, &MeshMaterial3d<WaterMaterial>)>,
) {
    let dt = time.map_or(0.0, |t| t.delta_secs());
    let base_color = session
        .as_deref_mut()
        .and_then(|s| s.host())
        .and_then(|h| h.objects().presentation())
        .and_then(|p| p.water_base_color)
        .map_or(Color::linear_rgba(1.0, 1.0, 1.0, 1.0), |[r, g, b, a]| {
            Color::linear_rgba(
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                f32::from(a) / 255.0,
            )
        });
    for (mut water, material_handle) in &mut query {
        let next_frame = water.advance(dt);
        if let Some(mut material) = materials.get_mut(&material_handle.0) {
            if let Some(frame) = next_frame {
                material.set_texture(frame);
            }
            if material.base_color() != base_color {
                material.set_base_color(base_color);
            }
        }
    }
}

fn parse_water_cells(profile: &pcx_tera::WaterProfile<'_>) -> Result<f32, String> {
    let Some(raw) = profile.field("cells") else {
        return Ok(1.0);
    };
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Ok(1.0);
    }
    let cells = trimmed
        .parse::<f32>()
        .map_err(|_| format!("selected row cells {raw:?} is not a positive number"))?;
    if !(cells.is_finite() && cells > 0.0) {
        return Err(format!("selected row cells {raw:?} must be positive"));
    }
    Ok(cells)
}

fn parse_water_tex_rate(profile: &pcx_tera::WaterProfile<'_>) -> Result<f32, String> {
    let Some(raw) = profile.field("texRate") else {
        return Ok(0.0);
    };
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Ok(0.0);
    }
    let rate = trimmed
        .parse::<f32>()
        .map_err(|_| format!("selected row texRate {raw:?} is not a number"))?;
    if !(rate.is_finite() && rate >= 0.0) {
        return Err(format!("selected row texRate {raw:?} must be non-negative"));
    }
    Ok(rate)
}

fn parse_water_tex_offset(profile: &pcx_tera::WaterProfile<'_>) -> Result<i32, String> {
    let Some(raw) = profile.field("texOffset") else {
        return Ok(0);
    };
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Ok(0);
    }
    trimmed
        .parse::<i32>()
        .map_err(|_| format!("selected row texOffset {raw:?} is not an integer"))
}

/// Frame paths of the selected row: `texFile`, a two-digit index in
/// `0..numTex`, and the BLP extension.
fn selected_frame_paths(profile: &pcx_tera::WaterProfile<'_>) -> Result<Vec<String>, String> {
    let tex_file = profile
        .field("texFile")
        .ok_or("selected row has no texFile")?;
    let tex_file = tex_file.trim().trim_matches('"');
    if tex_file.is_empty() {
        return Err("selected row texFile is empty".into());
    }
    let num_tex = profile
        .field("numTex")
        .ok_or("selected row has no numTex")?;
    let count = num_tex
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("selected row numTex {num_tex:?} is not a count"))?;
    water_frame_paths(tex_file, count)
}

fn water_frame_paths(tex_file: &str, count: u32) -> Result<Vec<String>, String> {
    if count == 0 {
        return Err("selected row numTex is zero".into());
    }
    if count > WATER_FRAME_INDEX_LIMIT {
        return Err(format!(
            "selected row numTex {count} exceeds two-digit frame indices"
        ));
    }
    Ok((0..count)
        .map(|index| format!("{tex_file}{index:02}{WATER_FRAME_EXTENSION}"))
        .collect())
}

/// Source-authored water depth levels (`UI\MiscData.txt` `[Water]`) and
/// shallow/deep ARGB endpoints (`TerrainArt\Water.slk`), matching the native
/// 256-entry LUT built at `Warcraft III.exe` `0x74b980` + `0x715ce0`.
#[derive(Clone, Debug, PartialEq)]
struct WaterDepthLut {
    min_depth: f32,
    max_depth: f32,
    entries: [[u8; 4]; 256],
}

impl WaterDepthLut {
    fn from_sources(
        profile: &pcx_tera::WaterProfile<'_>,
        misc_bytes: &[u8],
    ) -> Result<Option<Self>, String> {
        let Some(smin) = water_slk_rgba(profile, "Smin")? else {
            return Ok(None);
        };
        let Some(smax) = water_slk_rgba(profile, "Smax")? else {
            return Ok(None);
        };
        let Some(dmin) = water_slk_rgba(profile, "Dmin")? else {
            return Ok(None);
        };
        let Some(dmax) = water_slk_rgba(profile, "Dmax")? else {
            return Ok(None);
        };
        let (min_depth, deep_level, max_depth) = read_water_depths(misc_bytes)?;
        let span = max_depth - min_depth;
        if !(span.is_finite() && span > 0.0) {
            return Err("UI\\MiscData.txt: Water MaxDepth must exceed MinDepth".into());
        }
        // Native `0x74b9f6..0x74ba07`: `cvttss2si((deep_level - min_depth) / (max_depth - min_depth) * 255.0)`.
        let deep_index = (((deep_level - min_depth) / span) * 255.0).clamp(0.0, 255.0) as usize;
        let mut entries = [[255u8; 4]; 256];
        fill_rgba_ramp(&mut entries, 0, deep_index, smin, smax);
        fill_rgba_ramp(&mut entries, deep_index, 255, dmin, dmax);
        Ok(Some(Self {
            min_depth,
            max_depth,
            entries,
        }))
    }

    fn sample(&self, depth: f32) -> [f32; 4] {
        let t = ((depth - self.min_depth) / (self.max_depth - self.min_depth)).clamp(0.0, 1.0);
        let idx = ((t * 255.0) as usize).min(255);
        self.entries[idx].map(|c| f32::from(c) / f32::from(u8::MAX))
    }
}

/// Linear channel ramp matching native `0x715ce0` (`cvttss2si(start + delta * (i / span))`).
fn fill_rgba_ramp(lut: &mut [[u8; 4]; 256], start: usize, end: usize, from: [u8; 4], to: [u8; 4]) {
    if start >= end {
        lut[start.min(255)] = to;
        return;
    }
    let span = (end - start) as f32;
    for (step, slot) in lut[start..=end].iter_mut().enumerate() {
        let t = (step as f32) / span;
        *slot = std::array::from_fn(|c| {
            let a = f32::from(from[c]);
            let d = f32::from(to[c]) - a;
            (a + d * t).clamp(0.0, 255.0) as u8
        });
    }
}

fn water_slk_rgba(
    profile: &pcx_tera::WaterProfile<'_>,
    prefix: &str,
) -> Result<Option<[u8; 4]>, String> {
    let keys = ["R", "G", "B", "A"].map(|suffix| format!("{prefix}_{suffix}"));
    let mut values = [0u8; 4];
    for (index, key) in keys.iter().enumerate() {
        let Some(raw) = profile.field(key) else {
            return Ok(None);
        };
        let parsed = raw
            .trim()
            .parse::<u8>()
            .map_err(|_| format!("Water.slk: invalid {key} byte {raw:?}"))?;
        values[index] = parsed;
    }
    Ok(Some(values))
}

fn read_water_depths(bytes: &[u8]) -> Result<(f32, f32, f32), String> {
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("UI\\MiscData.txt: invalid UTF-8: {e}"))?;
    let mut in_water = false;
    let mut min_depth = None;
    let mut deep_level = None;
    let mut max_depth = None;
    for raw_line in text.lines() {
        let line = raw_line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[')
            && let Some(section) = rest.strip_suffix(']')
        {
            in_water = section.trim().eq_ignore_ascii_case("water");
            continue;
        }
        if !in_water {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let parse_f32 = |name: &str| {
            value
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("UI\\MiscData.txt: invalid Water/{name}"))
        };
        if key.eq_ignore_ascii_case("MinDepth") {
            min_depth = Some(parse_f32("MinDepth")?);
        } else if key.eq_ignore_ascii_case("DeepLevel") {
            deep_level = Some(parse_f32("DeepLevel")?);
        } else if key.eq_ignore_ascii_case("MaxDepth") {
            max_depth = Some(parse_f32("MaxDepth")?);
        }
    }
    Ok((
        min_depth.ok_or("UI\\MiscData.txt: missing Water/MinDepth")?,
        deep_level.ok_or("UI\\MiscData.txt: missing Water/DeepLevel")?,
        max_depth.ok_or("UI\\MiscData.txt: missing Water/MaxDepth")?,
    ))
}

fn prepare_water(
    terrain: &Terrain,
    reader: &pcx_assets::Resolver,
    read_limit: u64,
    device: Option<&WgpuLimits>,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    materials: &mut Assets<WaterMaterial>,
) -> Result<PreparedWater, MapGroundError> {
    use bevy::{
        asset::RenderAssetUsages,
        mesh::{Indices, PrimitiveTopology},
        render::render_resource::TextureFormat,
    };
    use pcx_tera::{WaterBudget, WaterData, WaterProfile, WaterSelection};
    let read_error = |path: &str, detail: String| MapGroundError::Read {
        path: path.into(),
        detail,
    };
    let table_asset = reader
        .resolve_bounded("TerrainArt\\Water.slk", read_limit)
        .map_err(|e| read_error("TerrainArt\\Water.slk", e.to_string()))?;
    let table = pcx_slq::Table::parse(&table_asset.bytes)
        .map_err(|e| read_error("TerrainArt\\Water.slk", e.to_string()))?;
    let tile = pcx_tera::world::TILE_XY;
    let profile = WaterProfile::open_scaled(
        &table,
        "TerrainArt\\Water.slk",
        WaterSelection::Tileset,
        terrain,
        tile,
    )
    .map_err(|e| read_error("TerrainArt\\Water.slk", e.to_string()))?;
    let corners = terrain.corner_count();
    let tiles = usize::try_from(terrain.width())
        .ok()
        .and_then(|w| usize::try_from(terrain.height()).ok()?.checked_mul(w))
        .ok_or(MapGroundError::Allocation)?;
    let budget = WaterBudget {
        max_vertices: u64::try_from(corners).map_err(|_| MapGroundError::Allocation)? * 4,
        max_indices: u64::try_from(tiles).map_err(|_| MapGroundError::Allocation)? * 6,
    };
    let data = WaterData::new(terrain, "selected map", "war3map.w3e")
        .map_err(|e| read_error("war3map.w3e", e.to_string()))?;
    let mesh = data
        .mesh(&profile, &budget)
        .map_err(|e| read_error("war3map.w3e", e.to_string()))?;
    if mesh.wet_tiles == 0 {
        return Ok(None);
    }
    let frame_paths = selected_frame_paths(&profile)
        .map_err(|detail| read_error("TerrainArt\\Water.slk", detail))?;
    let water_cells = parse_water_cells(&profile)
        .map_err(|detail| read_error("TerrainArt\\Water.slk", detail))?;
    let tex_rate = parse_water_tex_rate(&profile)
        .map_err(|detail| read_error("TerrainArt\\Water.slk", detail))?;
    let tex_offset = parse_water_tex_offset(&profile)
        .map_err(|detail| read_error("TerrainArt\\Water.slk", detail))?;
    let mut frames = Vec::new();
    frames
        .try_reserve_exact(frame_paths.len())
        .map_err(|_| MapGroundError::Allocation)?;
    for path in &frame_paths {
        let asset = reader
            .resolve_bounded(path, read_limit)
            .map_err(|e| read_error(path, e.to_string()))?;
        let loaded = pcx_gfx::load_mipmapped_image_bounded(&asset.bytes, path, 8 << 20)
            .map_err(|e| read_error(path, e.to_string()))?;
        if loaded.width == 0 || loaded.height == 0 {
            return Err(read_error(path, "water frame is empty".into()));
        }
        if let Some(limits) = device
            && (loaded.width > limits.max_texture_dimension_2d
                || loaded.height > limits.max_texture_dimension_2d)
        {
            return Err(read_error(path, "water frame exceeds device limits".into()));
        }
        frames.push((loaded, asset));
    }
    let mut frame_handles = Vec::new();
    frame_handles
        .try_reserve_exact(frames.len())
        .map_err(|_| MapGroundError::Allocation)?;
    let mut receipts = Vec::new();
    receipts
        .try_reserve_exact(frames.len() + 1)
        .map_err(|_| MapGroundError::Allocation)?;
    receipts.push(receipt(&table_asset));
    for (loaded, asset) in frames {
        use bevy::image::{
            ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor,
        };
        // Campaign scene cameras composite in numeric sRGB working channels
        // (`CompositingSpace::Srgb`), so keep authored water texels and mip
        // levels numeric.
        let mut water_image = pcx_gfx::viewer::rgba_image(&loaded);
        water_image.texture_descriptor.format = TextureFormat::Rgba8Unorm;
        // Water mesh UVs span tile coordinates `[cx, cy]`, so the sampler must
        // repeat across tiles rather than clamping to the border texel.
        water_image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            address_mode_w: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            ..default()
        });
        frame_handles.push(images.add(water_image));
        receipts.push(receipt(&asset));
    }
    let water_frames = WaterFrames::new(frame_handles, tex_rate, tex_offset);
    let material = materials.add(WaterMaterial::new(water_frames.current_handle()));
    let mut render_mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    );
    // Terrain `(x east, y north, z up)` becomes Bevy `(x, z, -y)`, matching the
    // ground mesh convention so floating/amphibious actors sample the same
    // surface the renderer draws. Bridge decks use the admitted
    // `BridgeDeckTable`; see `WaterPublication`.
    let positions: Vec<[f32; 3]> = mesh
        .positions
        .iter()
        .map(|[x, y, z]| [*x, *z, -*y])
        .collect();
    if let Ok(misc_asset) = reader.resolve_bounded("UI\\MiscData.txt", read_limit)
        && let Some(lut) = WaterDepthLut::from_sources(&profile, &misc_asset.bytes)
            .map_err(|detail| read_error("UI\\MiscData.txt", detail))?
    {
        let colors: Vec<[f32; 4]> = mesh
            .positions
            .iter()
            .zip(&mesh.uvs)
            .map(|([_, _, water_z], [u, v])| {
                let cx = (*u).round().clamp(0.0, terrain.width() as f32) as u32;
                let cy = (*v).round().clamp(0.0, terrain.height() as f32) as u32;
                let ground_z =
                    pcx_tera::corner_world(terrain, cx, cy).map_or(*water_z, |corner| corner[2]);
                lut.sample(*water_z - ground_z)
            })
            .collect();
        render_mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
        receipts.push(receipt(&misc_asset));
    } else {
        render_mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[1.0_f32; 4]; positions.len()]);
    }
    // Native `Warcraft III.exe` `0x74a16f..0x74a495`: one water texture tiles
    // across `Water.slk` `cells` terrain tiles (`u = cx / cells, v = cy / cells`).
    let inv_cells = 1.0 / water_cells;
    let uvs: Vec<[f32; 2]> = mesh
        .uvs
        .iter()
        .map(|[u, v]| [*u * inv_cells, *v * inv_cells])
        .collect();
    render_mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    render_mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    render_mesh.insert_indices(Indices::U32(mesh.indices.clone()));
    let handle = meshes.add(render_mesh);
    Ok(Some((handle, material, water_frames, receipts)))
}

fn prepare_shadow(
    terrain: &Terrain,
    reader: &pcx_assets::Resolver,
    receipts: &BindingReceipts,
    limit: u64,
    device: Option<&WgpuLimits>,
) -> Result<(Image, Vec4, [u8; 4], AssetReceipt), MapGroundError> {
    let read_error = |path: &str, detail: String| MapGroundError::Read {
        path: path.into(),
        detail,
    };
    let source = reader
        .resolve_bounded(receipts.map.path.as_str(), limit)
        .map_err(|e| read_error("war3map.shd", e.to_string()))?;
    if receipt(&source) != receipts.map {
        return Err(read_error(
            "war3map.shd",
            "map differs from admitted receipt".into(),
        ));
    }
    let map =
        pcx_map::Map::parse(&source.bytes).map_err(|e| read_error("war3map.shd", e.to_string()))?;
    let budget = usize::try_from(limit)
        .map_err(|_| read_error("war3map.shd", "read budget overflow".into()))?;
    let raw = map
        .extract_checked(
            receipts.map.path.as_str(),
            "war3map.shd",
            pcx_mpq::checked::ReadBudget {
                max_archive_bytes: budget,
                max_archive_table_bytes: budget,
                max_raw_packed_bytes: budget,
                max_decoded_bytes: budget,
            },
        )
        .map_err(|e| read_error("war3map.shd", e.to_string()))?
        .ok_or_else(|| read_error("war3map.shd", "missing authored shadow mask".into()))?;
    let mask = pcx_map::Shadows::from_bytes(raw, terrain.width(), terrain.height())
        .map_err(|e| read_error("war3map.shd", e.to_string()))?;
    let max_dimension = device.map_or(u32::MAX, |d| d.max_texture_dimension_2d);
    let image = shadow_image(&mask, max_dimension).map_err(|e| read_error("war3map.shd", e))?;
    let profile = reader
        .resolve_bounded("UI\\MiscData.txt", limit)
        .map_err(|e| read_error("UI\\MiscData.txt", e.to_string()))?;
    let color = pcx_objects::editor::fog_boundary::ShadowColor::read(&profile.bytes, budget)
        .map_err(|e| read_error("UI\\MiscData.txt", e))?
        .0;
    let (x, y) = terrain.origin();
    let [end_x, end_y, _] = pcx_tera::corner_world(terrain, terrain.width(), terrain.height())
        .ok_or_else(|| read_error("war3map.shd", "missing terrain extent".into()))?;
    let bounds = Vec4::new(x, y, end_x - x, end_y - y);
    if !bounds.is_finite() || bounds.z <= 0.0 || bounds.w <= 0.0 {
        return Err(read_error("war3map.shd", "invalid terrain extent".into()));
    }
    Ok((image, bounds, color, receipt(&profile)))
}

fn shadow_image(mask: &pcx_map::Shadows, max_dimension: u32) -> Result<Image, String> {
    use bevy::{
        asset::RenderAssetUsages,
        render::render_resource::{Extent3d, TextureDimension, TextureFormat},
    };
    let width = u32::try_from(mask.columns()).map_err(|_| "shadow width overflow")?;
    let height = u32::try_from(mask.rows()).map_err(|_| "shadow height overflow")?;
    if width == 0 || height == 0 || width > max_dimension || height > max_dimension {
        return Err("shadow grid exceeds active texture limits or is empty".into());
    }
    // SHD rows increase in world Y; the shader samples in the same coordinate system.
    let mut image = Image::new(
        Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        mask.raw().to_vec(),
        TextureFormat::R8Unorm,
        RenderAssetUsages::default(),
    );
    image.sampler = bevy::image::ImageSampler::linear();
    Ok(image)
}

fn prepare_draw(
    terrain: &Terrain,
    reader: &pcx_assets::Resolver,
    read_limit: u64,
    memory: GroundMemory,
    texture_limits: Option<&WgpuLimits>,
    assets: (
        &mut Assets<Mesh>,
        &mut Assets<Image>,
        &mut Assets<GroundMaterial>,
    ),
) -> Result<(GroundDraw, Vec<AssetReceipt>), MapGroundError> {
    let (meshes, images, materials) = assets;
    let slk = reader
        .resolve_bounded(TERRAIN_SLK, read_limit)
        .map_err(|error| MapGroundError::Read {
            path: TERRAIN_SLK.to_owned(),
            detail: error.to_string(),
        })?;
    let catalog =
        TileCatalog::from_terrain_slk(&slk.bytes).map_err(|error| MapGroundError::Catalog {
            path: TERRAIN_SLK.to_owned(),
            detail: error.to_string(),
        })?;
    let mut receipts = Vec::new();
    receipts
        .try_reserve_exact(terrain.slots().len() + 1)
        .map_err(|_| MapGroundError::Allocation)?;
    receipts.push(receipt(&slk));
    let slots = load_slot_blps(terrain, &catalog, |path| {
        let asset = reader
            .resolve_bounded(path, read_limit)
            .map_err(|error| error.to_string())?;
        receipts.push(receipt(&asset));
        Ok(asset.bytes)
    })?;
    let draw = spawn_admitted(
        terrain,
        &slots,
        memory,
        texture_limits,
        meshes,
        images,
        materials,
    )?;
    Ok((draw, receipts))
}

fn entity_from_draw(commands: &mut Commands, draw: &GroundDraw) -> Option<Entity> {
    let mesh = draw.mesh.clone()?;
    let material = draw.material.clone()?;
    Some(
        commands
            .spawn((
                Mesh3d(mesh),
                MeshMaterial3d(material),
                bevy::camera::visibility::RenderLayers::layer(crate::campaign_camera::RENDER_LAYER),
            ))
            .id(),
    )
}

fn replace_entity(
    commands: &mut Commands,
    publication: &mut GroundPublication,
    next: Option<Entity>,
) {
    if let Some(previous) = publication.entity.take() {
        commands.entity(previous).despawn();
    }
    publication.entity = next;
}

/// Resolve each terrain slot through the catalog and the caller's reader.
///
/// A missing catalog row is an error. Slot 0 is not substituted.
pub fn load_slot_blps(
    terrain: &Terrain,
    catalog: &TileCatalog,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<SlotBlp>, MapGroundError> {
    if terrain.slots().len() > pcx_gfx::ground::MAX_GROUND_SLOTS {
        return Err(GroundError::TooManySlots {
            count: terrain.slots().len(),
        }
        .into());
    }
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(terrain.slots().len())
        .map_err(|_| MapGroundError::Allocation)?;
    for fourcc in terrain.slots() {
        let source = catalog
            .blp_path(*fourcc)
            .ok_or(MapGroundError::MissingCatalog { fourcc: *fourcc })?;
        let bytes = read(&source).map_err(|detail| MapGroundError::Read {
            path: source.clone(),
            detail,
        })?;
        slots.push(SlotBlp {
            fourcc: *fourcc,
            source,
            bytes,
        });
    }
    Ok(slots)
}

/// Decode and publish the ground draw. `memory` is the caller's retained and
/// transient budget, separate from menu image budgets.
pub fn spawn_admitted(
    terrain: &Terrain,
    slots: &[SlotBlp],
    memory: GroundMemory,
    texture_limits: Option<&WgpuLimits>,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    materials: &mut Assets<GroundMaterial>,
) -> Result<GroundDraw, MapGroundError> {
    let mut borrowed = Vec::new();
    borrowed
        .try_reserve_exact(slots.len())
        .map_err(|_| MapGroundError::Allocation)?;
    for slot in slots {
        borrowed.push(SelectedGroundBlp {
            fourcc: slot.fourcc,
            source: &slot.source,
            bytes: &slot.bytes,
        });
    }
    Ok(spawn_admitted_ground(
        terrain,
        &borrowed,
        memory,
        texture_limits,
        meshes,
        images,
        materials,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn shadow_grid_keeps_source_orientation_values_and_device_limits() {
        let mut cells = vec![0; 32];
        cells[0] = 37;
        cells[31] = 191;
        let mask = pcx_map::Shadows::from_bytes(cells.clone(), 2, 1).unwrap();
        let image = shadow_image(&mask, 8).unwrap();
        assert_eq!(image.width(), 8);
        assert_eq!(image.height(), 4);
        assert_eq!(image.data.unwrap(), cells);
        assert!(shadow_image(&mask, 7).is_err());
        assert!(shadow_image(&pcx_map::Shadows::from_bytes(vec![], 0, 1).unwrap(), 8).is_err());
    }

    fn catalog() -> TileCatalog {
        let text = "ID;PWXL;N;E\r\nC;Y1;X1;K\"tileID\"\r\nC;X2;K\"dir\"\r\nC;X3;K\"file\"\r\nC;Y2;X1;K\"Ldrt\"\r\nC;X2;K\"TerrainArt\\LordaeronSummer\"\r\nC;X3;K\"LordaeronSummer\"\r\nE\r\n";
        TileCatalog::from_terrain_slk(text.as_bytes()).unwrap()
    }

    fn terrain(nibble: u8) -> Terrain {
        let mut bytes = pcx_map::TERRAIN_MAGIC.to_vec();
        bytes.extend(pcx_map::TERRAIN_VERSION.to_le_bytes());
        // Tileset `L` (Lordaeron summer), matching the `Ldrt` tile below.
        bytes.push(b'L');
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(1u32.to_le_bytes());
        bytes.extend_from_slice(b"Ldrt");
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(0.0f32.to_le_bytes());
        bytes.extend(0.0f32.to_le_bytes());
        for _ in 0..4 {
            bytes.extend(8192u16.to_le_bytes());
            bytes.extend(0u16.to_le_bytes());
            bytes.push(nibble);
            bytes.push(0);
            bytes.push(0);
        }
        Terrain::from_bytes(bytes).unwrap()
    }

    fn sheet() -> Vec<u8> {
        let payload_at = 0x9Cu32 + 256 * 4;
        let mut bytes = vec![0u8; payload_at as usize + 16];
        bytes[0..4].copy_from_slice(b"BLP1");
        bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        bytes[0x0C..0x10].copy_from_slice(&4u32.to_le_bytes());
        bytes[0x10..0x14].copy_from_slice(&4u32.to_le_bytes());
        bytes[0x1C..0x20].copy_from_slice(&payload_at.to_le_bytes());
        bytes[0x5C..0x60].copy_from_slice(&16u32.to_le_bytes());
        for index in 0..256 {
            let at = 0x9C + index * 4;
            let entry: [u8; 4] = if index == 0 {
                [0, 255, 0, 255]
            } else {
                [0, 0, 0, 255]
            };
            bytes[at..at + 4].copy_from_slice(&entry);
        }
        bytes
    }

    fn sample_receipts() -> Arc<BindingReceipts> {
        use crate::map_binding::AssetReceipt;
        use pcx_assets::{AssetPath, LayerKind, Provenance, SourceInfo};
        let source = SourceInfo {
            id: "fixture".into(),
            kind: LayerKind::Mpq,
            origin: "fixture-origin".into(),
            version: Some("fixture".into()),
        };
        let receipt = AssetReceipt {
            path: AssetPath::new("fixture.blp").unwrap(),
            provenance: Provenance {
                source,
                archive_priority: Some(1),
                locator: "fixture.blp".into(),
                byte_length: 1,
            },
            hash: 1,
        };
        Arc::new(BindingReceipts {
            map: receipt.clone(),
            common: receipt.clone(),
            blizzard: receipt,
            catalog: Vec::new(),
            missing_catalog: Vec::new(),
            units: None,
            items: None,
        })
    }

    #[test]
    fn the_hook_resolves_catalog_bytes_and_spawns_the_ground_draw() {
        let terrain = terrain(0);
        let slots = load_slot_blps(&terrain, &catalog(), |path| {
            assert_eq!(path, "TerrainArt\\LordaeronSummer\\LordaeronSummer.blp");
            Ok(sheet())
        })
        .unwrap();
        let mut meshes = Assets::default();
        let mut images = Assets::default();
        let mut materials = Assets::default();
        let draw = spawn_admitted(
            &terrain,
            &slots,
            GroundMemory {
                retained_bytes: 64,
                transient_bytes: 256,
            },
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap();
        let mut world = World::new();
        let entity = entity_from_draw(&mut world.commands(), &draw).unwrap();
        world.flush();
        assert!(world.get::<Mesh3d>(entity).is_some());
        assert_eq!(
            world.get::<bevy::camera::visibility::RenderLayers>(entity),
            Some(&bevy::camera::visibility::RenderLayers::layer(
                crate::campaign_camera::RENDER_LAYER
            ))
        );
        assert!(
            world
                .get::<MeshMaterial3d<GroundMaterial>>(entity)
                .is_some()
        );
    }

    #[test]
    fn a_missing_catalog_row_or_failed_budget_publishes_nothing() {
        let missing = {
            let mut bytes = pcx_map::TERRAIN_MAGIC.to_vec();
            bytes.extend(pcx_map::TERRAIN_VERSION.to_le_bytes());
            bytes.push(0);
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(1u32.to_le_bytes());
            bytes.extend_from_slice(b"ZZZZ");
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(0.0f32.to_le_bytes());
            bytes.extend(0.0f32.to_le_bytes());
            for _ in 0..4 {
                bytes.extend(8192u16.to_le_bytes());
                bytes.extend(0u16.to_le_bytes());
                bytes.extend_from_slice(&[0, 0, 0]);
            }
            Terrain::from_bytes(bytes).unwrap()
        };
        let error = load_slot_blps(&missing, &catalog(), |_| Ok(sheet())).unwrap_err();
        assert_eq!(error, MapGroundError::MissingCatalog { fourcc: *b"ZZZZ" });

        let terrain = terrain(0);
        let slots = load_slot_blps(&terrain, &catalog(), |_| Ok(sheet())).unwrap();
        let mut meshes = Assets::default();
        let mut images = Assets::default();
        let mut materials = Assets::default();
        let error = spawn_admitted(
            &terrain,
            &slots,
            GroundMemory {
                retained_bytes: 63,
                transient_bytes: 256,
            },
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            MapGroundError::Ground(GroundError::RetainedBytes {
                needed: 64,
                limit: 63,
                ..
            })
        ));
        assert!(images.iter().next().is_none());
        assert!(meshes.iter().next().is_none());
        assert!(materials.iter().next().is_none());
        assert!(
            entity_from_draw(
                &mut World::new().commands(),
                &GroundDraw {
                    mesh: None,
                    material: None
                }
            )
            .is_none()
        );
    }

    #[test]
    fn budgets_and_a_missing_reader_are_refused() {
        let error = require_budget(&GroundSupply::default(), 7).unwrap_err();
        assert_eq!(
            error,
            MapGroundError::InputRevision {
                supply: 0,
                binding: 7
            }
        );
        let partial = GroundSupply {
            revision: 7,
            read_limit: Some(32),
            memory: None,
        };
        assert_eq!(
            require_budget(&partial, 7).unwrap_err(),
            MapGroundError::MissingBudgets { binding: 7 }
        );
        let sources = SelectedMapSources::default();
        assert!(matches!(
            require_reader(&sources, &sample_receipts()),
            Err(MapGroundError::MissingSourceReader)
        ));
    }

    #[test]
    fn the_publisher_draws_nothing_without_an_admitted_map() {
        let mut app = App::new();
        crate::map_requests::install(&mut app);
        register_publisher(&mut app);
        app.init_resource::<Assets<Mesh>>();
        app.init_resource::<Assets<Image>>();
        app.init_resource::<Assets<GroundMaterial>>();
        app.update();
        let publication = app.world().resource::<GroundPublication>();
        assert!(publication.entity.is_none());
        assert!(publication.last_error.is_none());
    }

    /// A `Water.slk` with one `LSha` row whose `texFile` and `numTex` cells are
    /// the given raw text. Passing `None` omits the `numTex` column.
    fn water_slk(tex_file: &str, num_tex: Option<&str>) -> Vec<u8> {
        let (header, cell) = match num_tex {
            Some(num_tex) => ("C;X4;K\"numTex\"\r\n", format!("C;X4;K{num_tex}\r\n")),
            None => ("", String::new()),
        };
        format!(
            "ID;PWXL;N;E\r\nC;Y1;X1;K\"waterID\"\r\nC;X2;K\"height\"\r\nC;X3;K\"texFile\"\r\n\
             {header}C;Y2;X1;K\"LSha\"\r\nC;X2;K-0.7\r\nC;X3;K\"{tex_file}\"\r\n{cell}E\r\n"
        )
        .into_bytes()
    }

    /// Fixture files under `.scratch/`, removed when dropped.
    struct FixtureDir(PathBuf);

    impl FixtureDir {
        fn new(name: &str, files: &[(&str, Vec<u8>)]) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../.scratch/water-fixtures")
                .join(format!(
                    "{}-{}-{name}",
                    std::process::id(),
                    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                ));
            let _ = std::fs::remove_dir_all(&root);
            for (path, bytes) in files {
                let at = root.join(path.replace('\\', "/"));
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(at, bytes).unwrap();
            }
            Self(root)
        }

        fn resolver(&self) -> pcx_assets::Resolver {
            let mode = pcx_assets::GameMode {
                build: pcx_assets::Build::V1_29b,
                addon: pcx_assets::Addon::Tft,
                assets: pcx_assets::AssetMode::Vanilla,
                behaviour: pcx_assets::Behaviour::Vanilla,
            };
            pcx_assets::Resolver::new(
                mode,
                Some(pcx_assets::OverrideDirectory::open(&self.0, "water-test", None).unwrap()),
                Vec::new(),
            )
            .unwrap()
        }
    }

    impl Drop for FixtureDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn wet_terrain_publishes_the_frame_sequence_named_by_its_row() {
        let frame = sheet();
        let fixture = FixtureDir::new(
            "sequence",
            &[
                (
                    "TerrainArt\\Water.slk",
                    water_slk(r"ReplaceableTextures\Water\Water", Some("3")),
                ),
                ("ReplaceableTextures\\Water\\Water00.blp", frame.clone()),
                ("ReplaceableTextures\\Water\\Water01.blp", frame.clone()),
                ("ReplaceableTextures\\Water\\Water02.blp", frame),
            ],
        );
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<WaterMaterial>::default();
        let prepared = prepare_water(
            &terrain(0x40),
            &fixture.resolver(),
            1 << 20,
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap();
        let (_, material, frames, receipts) = prepared.expect("wet terrain yields a water surface");
        assert_eq!(frames.frames.len(), 3);
        assert_eq!(images.len(), 3);
        assert_eq!(receipts.len(), 4);
        let mat = materials.get(&material).unwrap();
        assert_eq!(mat.texture(), Some(&frames.frames[0]));
        assert_eq!(mat.base_color(), Color::linear_rgba(1.0, 1.0, 1.0, 1.0));
        let first = images.get(&frames.frames[0]).unwrap();
        assert_eq!(
            first.texture_descriptor.format,
            bevy::render::render_resource::TextureFormat::Rgba8Unorm
        );
        let bevy::image::ImageSampler::Descriptor(sampler) = &first.sampler else {
            panic!("water sampler must configure Repeat address mode");
        };
        assert_eq!(
            sampler.address_mode_u,
            bevy::image::ImageAddressMode::Repeat
        );
        assert_eq!(
            sampler.address_mode_v,
            bevy::image::ImageAddressMode::Repeat
        );
    }

    #[test]
    fn water_frames_preserve_authored_blp_mipmaps() {
        let mut frame = vec![0u8; pcx_blp::PALETTE_BASE + 256 * 4];
        frame[..4].copy_from_slice(b"BLP1");
        for (offset, value) in [(4, 1u32), (8, 8), (12, 4), (16, 2), (20, 4), (24, 1)] {
            frame[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut expected = Vec::new();
        for (level, (count, rgba)) in [
            (8, [10u8, 40, 120, 200]),
            (2, [20, 60, 140, 210]),
            (1, [30, 80, 160, 220]),
        ]
        .into_iter()
        .enumerate()
        {
            let palette = pcx_blp::PALETTE_BASE + level * 4;
            frame[palette..palette + 4].copy_from_slice(&[rgba[2], rgba[1], rgba[0], 0]);
            let offset = pcx_blp::MIP_BASE + level * 4;
            let start = frame.len() as u32;
            frame[offset..offset + 4].copy_from_slice(&start.to_le_bytes());
            frame[offset + 64..offset + 68].copy_from_slice(&(count as u32 * 2).to_le_bytes());
            frame.extend(std::iter::repeat_n(level as u8, count));
            frame.extend(std::iter::repeat_n(rgba[3], count));
            expected.extend(rgba.repeat(count));
        }
        let fixture = FixtureDir::new(
            "water-mips",
            &[
                (
                    "TerrainArt\\Water.slk",
                    water_slk(r"ReplaceableTextures\Water\Water", Some("1")),
                ),
                ("ReplaceableTextures\\Water\\Water00.blp", frame),
            ],
        );
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<WaterMaterial>::default();
        let (_, _, frames, _) = prepare_water(
            &terrain(0x40),
            &fixture.resolver(),
            1 << 20,
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap()
        .expect("wet terrain yields a water surface");
        let image = images.get(&frames.frames[0]).unwrap();
        assert_eq!(
            image.texture_descriptor.format,
            bevy::render::render_resource::TextureFormat::Rgba8Unorm
        );
        assert_eq!(image.texture_descriptor.mip_level_count, 3);
        assert_eq!(image.data.as_deref(), Some(expected.as_slice()));
    }

    #[test]
    fn water_depth_lut_interpolates_shallow_and_deep_ramps_from_source_tables() {
        let slk = concat!(
            "ID;PWXL;N;E\r\n",
            "C;Y1;X1;K\"waterID\"\r\nC;X2;K\"height\"\r\n",
            "C;X3;K\"Smin_R\"\r\nC;X4;K\"Smin_G\"\r\nC;X5;K\"Smin_B\"\r\nC;X6;K\"Smin_A\"\r\n",
            "C;X7;K\"Smax_R\"\r\nC;X8;K\"Smax_G\"\r\nC;X9;K\"Smax_B\"\r\nC;X10;K\"Smax_A\"\r\n",
            "C;X11;K\"Dmin_R\"\r\nC;X12;K\"Dmin_G\"\r\nC;X13;K\"Dmin_B\"\r\nC;X14;K\"Dmin_A\"\r\n",
            "C;X15;K\"Dmax_R\"\r\nC;X16;K\"Dmax_G\"\r\nC;X17;K\"Dmax_B\"\r\nC;X18;K\"Dmax_A\"\r\n",
            "C;Y2;X1;K\"LSha\"\r\nC;X2;K-0.7\r\n",
            "C;X3;K10\r\nC;X4;K20\r\nC;X5;K30\r\nC;X6;K40\r\n",
            "C;X7;K110\r\nC;X8;K120\r\nC;X9;K130\r\nC;X10;K140\r\n",
            "C;X11;K50\r\nC;X12;K60\r\nC;X13;K70\r\nC;X14;K200\r\n",
            "C;X15;K150\r\nC;X16;K160\r\nC;X17;K170\r\nC;X18;K255\r\n",
            "E\r\n"
        );
        let misc = b"[Water]\nMinDepth=10\nDeepLevel=60\nMaxDepth=110\n";
        let table = pcx_slq::Table::parse(slk.as_bytes()).unwrap();
        let profile = pcx_tera::WaterProfile::open(
            &table,
            "Water.slk",
            pcx_tera::WaterSelection::Tileset,
            &terrain(0x40),
        )
        .unwrap();
        let lut = WaterDepthLut::from_sources(&profile, misc)
            .unwrap()
            .expect("depth LUT built");
        assert_eq!(lut.entries[0], [10, 20, 30, 40]);
        // At `DeepLevel` (`(60 - 10) / (110 - 10) * 255 = 127`), second ramp starts at `Dmin`.
        assert_eq!(lut.entries[127], [50, 60, 70, 200]);
        assert_eq!(lut.entries[255], [150, 160, 170, 255]);
        assert_eq!(
            lut.sample(10.0),
            [10u8, 20, 30, 40].map(|c| f32::from(c) / 255.0)
        );
        assert_eq!(
            lut.sample(110.0),
            [150u8, 160, 170, 255].map(|c| f32::from(c) / 255.0)
        );
    }

    #[test]
    fn water_frames_advance_by_tex_rate_and_offset() {
        let mut images = Assets::<Image>::default();
        let handles: Vec<_> = (0..4).map(|_| images.add(Image::default())).collect();
        let mut clock = WaterFrames::new(handles.clone(), 2.0, 1);
        assert_eq!(clock.current_handle(), Some(handles[1].clone()));
        assert_eq!(clock.advance(0.25), None);
        assert_eq!(clock.advance(0.25), Some(handles[2].clone()));
        assert_eq!(clock.advance(0.5), Some(handles[3].clone()));
        assert_eq!(clock.advance(0.5), Some(handles[0].clone()));
        assert_eq!(clock.advance(0.5), Some(handles[1].clone()));
    }

    #[test]
    fn a_missing_frame_refuses_the_surface_and_publishes_no_images() {
        let frame = sheet();
        let fixture = FixtureDir::new(
            "missing-frame",
            &[
                (
                    "TerrainArt\\Water.slk",
                    water_slk(r"ReplaceableTextures\Water\Water", Some("3")),
                ),
                ("ReplaceableTextures\\Water\\Water00.blp", frame.clone()),
                ("ReplaceableTextures\\Water\\Water01.blp", frame),
            ],
        );
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<WaterMaterial>::default();
        let error = prepare_water(
            &terrain(0x40),
            &fixture.resolver(),
            1 << 20,
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap_err();
        assert!(matches!(
            &error,
            MapGroundError::Read { path, .. }
                if path.as_str() == r"ReplaceableTextures\Water\Water02.blp"
        ));
        assert!(images.iter().next().is_none());
    }

    #[test]
    fn frame_names_follow_the_row_texfile_and_count() {
        assert_eq!(
            water_frame_paths(r"ReplaceableTextures\Water\Water", 3).unwrap(),
            [
                r"ReplaceableTextures\Water\Water00.blp",
                r"ReplaceableTextures\Water\Water01.blp",
                r"ReplaceableTextures\Water\Water02.blp",
            ]
        );
        let full = water_frame_paths("X", 100).unwrap();
        assert_eq!(full.len(), 100);
        assert_eq!(full[99], "X99.blp");
        assert_eq!(
            water_frame_paths("X", 0).unwrap_err(),
            "selected row numTex is zero"
        );
        assert!(
            water_frame_paths("X", 101)
                .unwrap_err()
                .contains("exceeds two-digit")
        );
    }

    #[test]
    fn the_selected_row_must_supply_a_texfile_and_a_count() {
        let selected = |slk: Vec<u8>| {
            let table = pcx_slq::Table::parse(&slk).unwrap();
            let profile = pcx_tera::WaterProfile::open(
                &table,
                "Water.slk",
                pcx_tera::WaterSelection::Tileset,
                &terrain(0x40),
            )
            .unwrap();
            selected_frame_paths(&profile)
        };
        assert_eq!(
            selected(water_slk(r"ReplaceableTextures\Water\Water", Some("2"))).unwrap(),
            [
                r"ReplaceableTextures\Water\Water00.blp",
                r"ReplaceableTextures\Water\Water01.blp",
            ]
        );
        assert_eq!(
            selected(water_slk("", Some("2"))).unwrap_err(),
            "selected row texFile is empty"
        );
        assert_eq!(
            selected(water_slk("X", None)).unwrap_err(),
            "selected row has no numTex"
        );
        assert!(
            selected(water_slk("X", Some("two")))
                .unwrap_err()
                .contains("not a count")
        );
        assert!(
            selected(water_slk("X", Some("-1")))
                .unwrap_err()
                .contains("not a count")
        );
    }

    /// Pins the Legacy install's own archives the way the app's campaign
    /// recipe does. Reads archives only.
    fn legacy_resolver(install: &std::path::Path) -> pcx_assets::Resolver {
        use pcx_play::campaign_data_set::{CampaignRecipe, ImageRules};
        let image_path = install.join("Warcraft III.exe");
        let image = std::fs::read(&image_path).unwrap();
        let identity =
            pcx_play::campaign_inputs::client_identity(&image, &image_path.display().to_string());
        let rules = ImageRules::read(&image, identity).unwrap();
        CampaignRecipe::pin(
            install,
            pcx_assets::GameMode::default(),
            rules,
            &image,
            None,
            "VERSION_FROZEN_THRONE",
        )
        .unwrap()
        .base_resolver()
        .unwrap()
    }

    /// Every `Water.slk` data row names frames that resolve and decode from the
    /// install, and wet Human01 publishes its selected sequence.
    #[test]
    #[ignore = "requires PEACECRAFT3_INSTALL (Legacy install directory); reads original archives only"]
    fn shipped_water_rows_resolve_every_frame() {
        let install = PathBuf::from(
            std::env::var_os("PEACECRAFT3_INSTALL")
                .expect("set PEACECRAFT3_INSTALL to the Legacy install directory"),
        );
        let resolver = legacy_resolver(&install);
        let map_bytes = resolver
            .resolve_bounded("Maps\\Campaign\\Human01.w3m", 64 << 20)
            .unwrap()
            .bytes;
        let terrain = pcx_map::Map::parse(&map_bytes).unwrap().terrain().unwrap();
        const WATER_SLK: &str = "TerrainArt\\Water.slk";
        let slk = resolver.resolve_bounded(WATER_SLK, 4 << 20).unwrap();
        let table = pcx_slq::Table::parse(&slk.bytes).unwrap();

        // Row 1 is the header; data rows follow it.
        let mut failures = Vec::new();
        let mut frames_checked = 0usize;
        for index in 2..=table.row_count() {
            let water_id = table.by_name(index, "waterID").unwrap();
            let profile = pcx_tera::WaterProfile::open(
                &table,
                WATER_SLK,
                pcx_tera::WaterSelection::Explicit(water_id),
                &terrain,
            )
            .unwrap();
            let paths = match selected_frame_paths(&profile) {
                Ok(paths) => paths,
                Err(error) => {
                    failures.push(format!("{water_id}: {error}"));
                    continue;
                }
            };
            for path in paths {
                frames_checked += 1;
                let decoded = resolver
                    .resolve_bounded(&path, 8 << 20)
                    .map_err(|e| e.to_string())
                    .and_then(|asset| {
                        pcx_gfx::load_mipmapped_image_bounded(&asset.bytes, &path, 8 << 20)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    });
                if let Err(error) = decoded {
                    failures.push(format!("{water_id} {path}: {error}"));
                }
            }
        }
        assert!(frames_checked > 0, "no water rows were checked");
        assert!(
            failures.is_empty(),
            "unresolved water frames: {failures:#?}"
        );

        let selected = pcx_tera::WaterProfile::open(
            &table,
            WATER_SLK,
            pcx_tera::WaterSelection::Tileset,
            &terrain,
        )
        .unwrap();
        let expected = selected_frame_paths(&selected).unwrap();
        let mut meshes = Assets::<Mesh>::default();
        let mut images = Assets::<Image>::default();
        let mut materials = Assets::<WaterMaterial>::default();
        let (_, _, frames, _) = prepare_water(
            &terrain,
            &resolver,
            4 << 20,
            None,
            &mut meshes,
            &mut images,
            &mut materials,
        )
        .unwrap()
        .expect("wet Human01 yields a water surface");
        assert_eq!(frames.frames.len(), expected.len());
        println!(
            "water rows checked={} frames checked={frames_checked} selected={} frames={}",
            table.row_count().saturating_sub(1),
            selected.water_id(),
            frames.frames.len()
        );
    }
}
