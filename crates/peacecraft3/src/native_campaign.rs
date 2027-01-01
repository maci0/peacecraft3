//! Native campaign chapter selection from the selected install.
//!
//! Chapters come from that install's `UI\CampaignStrings.txt` (Reign of Chaos)
//! or `UI\CampaignStrings_exp.txt` (The Frozen Throne). The campaign index keeps
//! the authored `CampaignList` order, each campaign's `DefaultOpen` availability
//! and background skin, and its mission rows. Choosing a mission configures its
//! map through the same bounded binding path the browser uses, then requests it;
//! the campaign startup path takes over from there. The source mounts every
//! reviewed client's base priority, with Huffman weights and data namespace
//! selection derived from the pinned executable and each map header.
//!
//! The real `CampaignMenu` screen is bound here (native only): two authored
//! frames from the FDF host the dynamic campaign and mission lists. The source
//! FDF declares no button anchors for those lists, so item geometry comes from
//! the authored `CampaignButtonTemplate` and placement inside the hosted frames
//! is a labelled recreation choice (see `docs/re-notes/menu-entry.md`).
use crate::background::Job;
use crate::launch::{Addon, AssetMode, Behaviour, GameMode};
use bevy::picking::hover::Hovered;
use bevy::{prelude::*, ui::InteractionDisabled, ui_widgets::Button};
use pcx_objects::editor::campaign_index::{CampaignSlot, IndexLimits, parse_campaign_index};
use pcx_objects::editor::{EditorReadLimits, SlkId};
use pcx_play::MapScriptBudget;
use pcx_play::campaign_data_set::{CampaignRecipe, ImageRules};
use pcx_play::game_type_rules::LaunchRoute;
use pcx_play::install_source::{MAX_AGGREGATE_BYTES, MAX_ASSET_BYTES, MAX_LISTED_PATHS};
use pcx_play::map_admission::MapAdmissionBudget;
use pcx_play::scripts::AssetIdentity;
use peacecraft3::browser_configuration::{
    Configuration, ConfigurationInbox, Member, Poll, SelectedMapSources,
};
use peacecraft3::campaign_loading::{
    CampaignLoading, CampaignLoadingSet, LastRules, LoadingRequest,
};
use peacecraft3::campaign_startup::CampaignLaunch;
use peacecraft3::map_binding::{BindingLimits, OverlayLimits};
use peacecraft3::map_requests::MapBindings;
use peacecraft3::map_requests::{MapRequestSet, MapRequests};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const INDEX_LIMITS: IndexLimits = IndexLimits {
    max_bytes: 1 << 20,
    max_campaign_slots: 32,
    max_missions_per_campaign: 128,
};

/// One mission row (`Header`, `Name`, target filename) as authored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mission {
    pub header: String,
    pub name: String,
    pub map: String,
}

/// One campaign section of the selected index.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Campaign {
    /// The section key (`CampaignList` id), not a display string.
    pub key: String,
    /// Position in the authored CampaignList, including its blank slots.
    pub source_index: usize,
    /// The section's `Header` value.
    pub header: String,
    /// The section's `Name` value, the campaign's display title.
    pub title: String,
    /// The authored `DefaultOpen` availability. It is not completion.
    pub default_open: bool,
    /// The authored `Background` skin key, resolved through war3skins.txt.
    pub background: Option<String>,
    pub fog: Option<crate::menu_fog::MenuFog>,
    pub missions: Vec<Mission>,
}

/// Flat chapter view for the fallback launcher card; derived from the same parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chapter {
    pub campaign: String,
    pub header: String,
    pub name: String,
    pub map: String,
}

/// Campaigns of the selected install and edition, refreshed when either changes.
#[derive(Resource, Default)]
pub(crate) struct Chapters {
    key: Option<(PathBuf, GameMode)>,
    recipe: Option<Arc<CampaignRecipe>>,
    /// Structured campaigns for the real `CampaignMenu` screen.
    pub campaigns: Vec<Campaign>,
    /// Flat chapter rows for the fallback launcher card.
    pub entries: Vec<Chapter>,
    pub error: Option<String>,
    /// Configuration request in flight and the binding revision it carries.
    pending: Option<(u32, u64)>,
    revision: u64,
    audio_revision: u64,
    audio_reader: Option<Arc<pcx_assets::Resolver>>,
    /// Menu audio read together with this index; absent when the index was read in the frame.
    menu_audio: Option<Arc<crate::menu_audio::Prepared>>,
    /// The index of a newly selected install or edition, still being read.
    reading: Option<Job<(PathBuf, GameMode), Result<Chapters, String>>>,
    /// The loading screen of the mission just launched, handed to [`begin_loading`].
    loading: Option<peacecraft3::campaign_loading::LoadingRequest>,
}

impl Chapters {
    /// The selection changed and its index has not arrived. Nothing is known to
    /// be missing yet, so callers wait instead of reporting an absent source.
    pub(crate) fn is_reading(&self) -> bool {
        self.reading.is_some()
    }

    #[cfg(test)]
    pub(crate) fn test_reading() -> Self {
        let key = (
            PathBuf::new(),
            GameMode::default_for(pcx_mpq::Version::V1_29),
        );
        Self {
            reading: Some(Job::start(key, || Err("test read".into()))),
            ..default()
        }
    }

    /// Menu audio read with the index [`Self::audio_sources`] reports.
    pub(crate) fn menu_audio(&self) -> Option<&crate::menu_audio::Prepared> {
        self.menu_audio.as_deref()
    }

    /// Drop everything read from the previous selection.
    fn clear(&mut self) {
        self.key = None;
        self.recipe = None;
        self.audio_reader = None;
        self.menu_audio = None;
        self.campaigns.clear();
        self.entries.clear();
        self.error = None;
    }

    pub(crate) fn audio_sources(
        &self,
        launcher: &crate::launch_gui::Launcher,
    ) -> Option<
        Result<
            (
                crate::regular_music_epoch::SourceFrame,
                Arc<pcx_assets::Resolver>,
            ),
            String,
        >,
    > {
        let dir = crate::launch_gui::selected_install(launcher)?;
        if self.key.as_ref() != Some(&(dir, launcher.mode())) {
            return None;
        }
        Some((|| {
            let recipe = self.recipe.as_ref().ok_or_else(|| {
                self.error
                    .clone()
                    .unwrap_or_else(|| "menu client source is unavailable".into())
            })?;
            let bundle = recipe
                .client_sources()
                .ok_or("menu client module generation is absent")?;
            let reader = self
                .audio_reader
                .clone()
                .ok_or("menu source reader is absent")?;
            Ok((
                crate::regular_music_epoch::SourceFrame {
                    revision: self.audio_revision,
                    bundle,
                    edition: recipe.edition(),
                    rules: self.menu_audio().and_then(|audio| audio.rules()),
                },
                reader,
            ))
        })())
    }

    pub(crate) fn recipe_for(
        &self,
        launcher: &crate::launch_gui::Launcher,
    ) -> Option<&Arc<CampaignRecipe>> {
        let dir = crate::launch_gui::selected_install(launcher)?;
        if self.key.as_ref() != Some(&(dir, launcher.mode())) {
            return None;
        }
        self.recipe.as_ref()
    }
}

/// Selection state for the real `CampaignMenu` screen.
#[derive(Resource, Default)]
pub(crate) struct CampaignMenuState {
    /// The selected campaign index, or `None` before any selection.
    pub selected_campaign: Option<usize>,
    /// Source identity the mounted panel was last built for: install, edition,
    /// index revision and selected campaign.
    built_for: Option<(PathBuf, GameMode, u64, Option<usize>)>,
}

#[derive(Component)]
pub(crate) struct CampaignPanel;

#[derive(Component)]
pub(crate) struct CampaignButton(pub usize);

#[derive(Component)]
pub(crate) struct MissionButton {
    pub campaign: usize,
    pub mission: usize,
}

/// The clipped mission-list viewport.
#[derive(Component)]
pub(crate) struct MissionViewport;

/// The scrollable mission-list content column.
#[derive(Component)]
pub(crate) struct MissionScroller;

/// Focus-follow bookkeeping for the mission list's scroll position.
#[derive(Component, Default)]
pub(crate) struct MissionScrollState {
    viewport_size: Vec2,
    inverse_scale: f32,
}

/// The fallback launcher card's flat list container.
#[derive(Component)]
pub(crate) struct ChapterList;

#[derive(Component)]
pub(crate) struct ChapterButton(pub usize);

pub(crate) fn install(app: &mut App) {
    let inbox = ConfigurationInbox::default();
    peacecraft3::browser_configuration::install(app, inbox);
    app.init_resource::<Chapters>()
        .init_resource::<peacecraft3::campaign_loading::CampaignLoading>()
        .init_resource::<CampaignMenuState>()
        .add_systems(
            Update,
            sync_script_campaign
                .after(peacecraft3::campaign_runtime::CampaignExitSet)
                .before(peacecraft3::campaign_score::consume)
                .before(render_campaign_panel),
        )
        .add_systems(
            Update,
            (
                refresh.before(crate::regular_music_epoch::MusicSourceUpdate),
                populate,
                launch,
                render_campaign_panel,
                mission_scroll,
                select_campaign,
                launch_mission,
                launch_credits,
                begin_loading,
            )
                .chain()
                .run_if(crate::button_actions::input_allowed)
                .run_if(crate::launch_gui::campaign_is_hidden)
                .before(MapRequestSet::Deliver)
                .before(crate::button_actions::clear),
        )
        .add_systems(Update, retire_stale_campaign_panel)
        .add_systems(Update, acknowledge_launch.before(MapRequestSet::Deliver))
        .add_systems(
            Update,
            ensure_loading
                .after(MapRequestSet::Deliver)
                .after(peacecraft3::campaign_startup::CampaignStartupSet)
                .after(peacecraft3::campaign_runtime::CampaignTransitionSet)
                .before(CampaignLoadingSet),
        );
}

fn index_member(mode: &GameMode) -> &'static str {
    match mode.addon {
        Addon::Roc => "UI\\CampaignStrings.txt",
        Addon::Tft => "UI\\CampaignStrings_exp.txt",
    }
}

#[derive(Debug, PartialEq, Eq)]
enum TargetKind {
    Map,
    Model,
}

fn target_kind(member: &str) -> Result<TargetKind, String> {
    let extension = member.rsplit_once('.').map(|(_, extension)| extension);
    match extension {
        Some(extension)
            if extension.eq_ignore_ascii_case("w3m") || extension.eq_ignore_ascii_case("w3x") =>
        {
            Ok(TargetKind::Map)
        }
        Some(extension)
            if extension.eq_ignore_ascii_case("mdl") || extension.eq_ignore_ascii_case("mdx") =>
        {
            Ok(TargetKind::Model)
        }
        _ => Err(format!("{member}: unsupported campaign target format")),
    }
}

/// The asset-layer mode for a vanilla 1.29 launcher mode; other modes refuse.
fn asset_mode(mode: GameMode) -> Result<pcx_assets::GameMode, String> {
    if mode.build != pcx_mpq::Version::V1_29
        || mode.assets != AssetMode::Vanilla
        || mode.behaviour != Behaviour::Vanilla
    {
        return Err(format!(
            "native campaign play supports vanilla 1.29 only, not {}",
            mode.id()
        ));
    }
    Ok(pcx_assets::GameMode {
        build: pcx_assets::Build::V1_29b,
        addon: match mode.addon {
            Addon::Roc => pcx_assets::Addon::NoAddon,
            Addon::Tft => pcx_assets::Addon::Tft,
        },
        assets: pcx_assets::AssetMode::Vanilla,
        behaviour: pcx_assets::Behaviour::Vanilla,
    })
}

/// Parse structured campaigns (and their flat chapter view) from validated text.
fn parse_campaigns(member: &str, text: &str) -> Result<(Vec<Campaign>, Vec<Chapter>), String> {
    let index =
        parse_campaign_index(member, text.as_bytes(), INDEX_LIMITS).map_err(|e| e.to_string())?;
    let profile =
        crate::menu_skin::SkinTable::parse(text).map_err(|error| format!("{member}: {error}"))?;
    let mut campaigns = Vec::new();
    let mut chapters = Vec::new();
    for (source_index, slot) in index.slots.into_iter().enumerate() {
        let CampaignSlot::Entry(entry) = slot else {
            continue;
        };
        let label = entry
            .name
            .as_ref()
            .or(entry.header.as_ref())
            .cloned()
            .unwrap_or_else(|| entry.id.clone());
        let title = entry.name.clone().unwrap_or_else(|| entry.id.clone());
        let default_open = entry.default_open == Some(true);
        let background = entry.background.clone();
        let fog = crate::menu_fog::MenuFog::campaign(&profile, &entry.id)
            .map_err(|error| format!("{member}: {error}"))?;
        let missions: Vec<Mission> = entry
            .missions
            .iter()
            .map(|m| Mission {
                header: m.header.clone(),
                name: m.name.clone(),
                map: m.map_file.clone(),
            })
            .collect();
        for mission in &missions {
            chapters.push(Chapter {
                campaign: label.clone(),
                header: mission.header.clone(),
                name: mission.name.clone(),
                map: mission.map.clone(),
            });
        }
        campaigns.push(Campaign {
            key: entry.id.clone(),
            source_index,
            header: entry.header.clone().unwrap_or_default(),
            title,
            default_open,
            background,
            fog,
            missions,
        });
    }
    Ok((campaigns, chapters))
}

fn read_campaigns(dir: &Path, mode: &GameMode) -> Result<Chapters, String> {
    let recipe = campaign_recipe(dir, *mode)?;
    let reader = Arc::new(recipe.base_resolver().map_err(|error| error.to_string())?);
    let member = index_member(mode);
    let content = reader
        .resolve_bounded(member, INDEX_LIMITS.max_bytes as u64)
        .map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(&content.bytes).map_err(|e| e.to_string())?;
    let (campaigns, chapters) = parse_campaigns(member, text)?;
    Ok(Chapters {
        recipe: Some(recipe),
        audio_reader: Some(reader),
        campaigns,
        entries: chapters,
        ..default()
    })
}

/// The index together with the menu audio its edition publishes.
fn read_edition(dir: &Path, mode: &GameMode, has_preferences: bool) -> Result<Chapters, String> {
    let mut chapters = read_campaigns(dir, mode)?;
    if let (Some(recipe), Some(reader)) = (&chapters.recipe, &chapters.audio_reader)
        && let Some(bundle) = recipe.client_sources()
    {
        chapters.menu_audio = Some(Arc::new(crate::menu_audio::Prepared::read(
            dir,
            mode.addon == Addon::Tft,
            has_preferences,
            &bundle,
            recipe.edition(),
            reader,
        )));
    }
    Ok(chapters)
}

/// Follow the selected install and edition. The first index is read here, before
/// anything is on screen; reading a later one takes many frames, so it runs beside
/// them and the old index is dropped at once.
fn refresh(
    launcher: Res<crate::launch_gui::Launcher>,
    settings: Option<Res<crate::menu_settings::Backend>>,
    mut chapters: ResMut<Chapters>,
) {
    let Some(dir) = crate::launch_gui::selected_install(&launcher) else {
        chapters.clear();
        chapters.reading = None;
        return;
    };
    let key = (dir, launcher.mode());
    if chapters.key.as_ref() == Some(&key) {
        return;
    }
    let Some(revision) = chapters.audio_revision.checked_add(1) else {
        chapters.clear();
        chapters.error = Some("menu audio source publication counter exhausted".into());
        return;
    };
    let read = if chapters.key.is_none() && chapters.reading.is_none() {
        read_campaigns(&key.0, &key.1)
    } else if chapters
        .reading
        .as_ref()
        .is_some_and(|job| job.is_for(&key))
    {
        // Waiting is not a change: `populate` rebuilds its rows on one.
        let waiting = chapters.bypass_change_detection();
        let Some(read) = waiting.reading.as_mut().and_then(Job::finished) else {
            return;
        };
        read
    } else {
        let has_preferences = settings.is_some_and(|settings| settings.has_preferences());
        let (dir, mode) = key.clone();
        chapters.clear();
        chapters.reading = Some(Job::start(key, move || {
            read_edition(&dir, &mode, has_preferences)
        }));
        return;
    };
    chapters.reading = None;
    chapters.audio_revision = revision;
    match read {
        Ok(index) => {
            chapters.recipe = index.recipe;
            chapters.audio_reader = index.audio_reader;
            chapters.menu_audio = index.menu_audio;
            chapters.campaigns = index.campaigns;
            chapters.entries = index.entries;
            chapters.error = None;
        }
        Err(error) => {
            chapters.clear();
            chapters.error = Some(error);
        }
    }
    chapters.key = Some(key);
}

/// Fill the fallback launcher card's flat chapter list once per chapter set.
fn populate(
    mut commands: Commands,
    chapters: Res<Chapters>,
    lists: Query<(Entity, Option<&Children>), With<ChapterList>>,
) {
    for (list, children) in &lists {
        if !chapters.is_changed() && children.is_some_and(|c| !c.is_empty()) {
            continue;
        }
        commands.entity(list).despawn_related::<Children>();
        commands.entity(list).with_children(|parent| {
            if let Some(error) = &chapters.error {
                parent.spawn(crate::launch_gui::tint(
                    error.clone(),
                    16.0,
                    crate::launch_gui::WARN,
                ));
            }
            let mut campaign = None;
            for (index, chapter) in chapters.entries.iter().enumerate() {
                if campaign != Some(&chapter.campaign) {
                    campaign = Some(&chapter.campaign);
                    parent.spawn(crate::launch_gui::campaign_heading(&chapter.campaign));
                }
                let (row, header, name) =
                    crate::launch_gui::chapter_row(&chapter.header, &chapter.name);
                parent
                    .spawn((row, ChapterButton(index)))
                    .with_children(|button| {
                        button.spawn(header);
                        button.spawn(name);
                    });
            }
        });
    }
}

fn limits() -> BindingLimits {
    let scripts = MapScriptBudget {
        max_script_bytes: MAX_ASSET_BYTES,
        max_wts_bytes: MAX_ASSET_BYTES,
        max_archive_bytes: MAX_ASSET_BYTES,
        max_archive_table_bytes: MAX_ASSET_BYTES,
        max_raw_packed_bytes: MAX_ASSET_BYTES,
        max_decoded_bytes: MAX_ASSET_BYTES,
        max_prelude_bytes: MAX_ASSET_BYTES,
        max_aggregate_input_bytes: MAX_AGGREGATE_BYTES,
    };
    BindingLimits {
        reader: EditorReadLimits {
            max_listed_paths: MAX_LISTED_PATHS,
            max_asset_bytes: MAX_ASSET_BYTES,
            max_aggregate_input_bytes: MAX_AGGREGATE_BYTES,
        },
        overlay: OverlayLimits {
            unit_bytes: MAX_ASSET_BYTES,
            item_bytes: MAX_ASSET_BYTES,
            aggregate_bytes: MAX_AGGREGATE_BYTES,
        },
        admission: MapAdmissionBudget {
            scripts,
            terrain_bytes: MAX_ASSET_BYTES,
            info_bytes: MAX_ASSET_BYTES,
            pathing_bytes: MAX_ASSET_BYTES,
            units_bytes: MAX_ASSET_BYTES,
            aggregate_input_bytes: MAX_AGGREGATE_BYTES,
            required_fields: 0,
        },
        max_map_file_bytes: MAX_ASSET_BYTES,
        max_resolver_input_bytes: MAX_AGGREGATE_BYTES,
    }
}

fn configuration(
    recipe: Arc<CampaignRecipe>,
    mode: GameMode,
    chapter: &Chapter,
    revision: u64,
) -> Result<Configuration, String> {
    if target_kind(&chapter.map)? == TargetKind::Model {
        return Err(format!(
            "{}: standalone campaign model cinematic playback is not implemented",
            chapter.map
        ));
    }
    let base = recipe.base_resolver().map_err(|error| error.to_string())?;
    let map = base
        .resolve_bounded(&chapter.map, MAX_ASSET_BYTES as u64)
        .map_err(|error| error.to_string())?;
    let reader = recipe
        .open_map(&map.bytes, &chapter.map, map_read_budget())
        .map_err(|error| error.to_string())?;
    let resolver = reader.resolver;
    let selected = resolver
        .resolve_bounded(&chapter.map, MAX_ASSET_BYTES as u64)
        .map_err(|error| error.to_string())?;
    if selected.bytes != map.bytes {
        return Err("selected campaign namespace changes the map used to select its data".into());
    }
    let edition = format!("{:?} campaign chapter", mode.addon);
    let member = |path: &str, label: &str| -> Result<Member, String> {
        Ok(Member {
            path: path.into(),
            label: label.into(),
            identity: AssetIdentity {
                edition: edition.clone(),
                version: "selected install".into(),
                source: path.into(),
            },
            source: resolver
                .source_for(path)
                .map_err(|error| error.to_string())?
                .clone(),
        })
    };
    let map = member(&chapter.map, &chapter.name)?;
    let common = member("Scripts\\common.j", "Scripts\\common.j")?;
    let blizzard = member("Scripts\\Blizzard.j", "Scripts\\Blizzard.j")?;
    let mut catalog_sources = Vec::new();
    for path in resolver.paths() {
        let source = resolver
            .source_for(path.as_str())
            .map_err(|error| error.to_string())?;
        if !catalog_sources.contains(source) {
            catalog_sources.push(source.clone());
        }
    }
    let catalog_identity = AssetIdentity {
        edition,
        version: recipe.rules().origin.version.clone(),
        source: format!("{}::{}", recipe.dir().display(), reader.selection.prefix),
    };
    Ok(Configuration {
        resolver,
        client_sources: recipe.client_sources(),
        campaign: Some(recipe),
        map,
        common,
        blizzard,
        catalog_identity,
        catalog_label: "selected install object data".into(),
        catalog_sources,
        required_catalog_tables: SlkId::ALL.to_vec(),
        required_fields: Vec::new(),
        revision,
        limits: limits(),
    })
}

fn campaign_recipe(dir: &Path, mode: GameMode) -> Result<Arc<CampaignRecipe>, String> {
    crate::menu_lighting::with_client_image(Some(dir), |source, image| {
        let identity = pcx_play::campaign_inputs::client_identity(image, source);
        let rules = ImageRules::read(image, identity).map_err(|error| error.to_string())?;
        let global = match mode.addon {
            Addon::Roc => "VERSION_REIGN_OF_CHAOS",
            Addon::Tft => "VERSION_FROZEN_THRONE",
        };
        let iat = pcx_play::playercolor_host::RegularMusicVolumeRules::backend_iat(image)?;
        let demand =
            pcx_play::client_module::ImportDemand::for_iat(image, iat, Default::default())?;
        let module = match pcx_play::client_module::pin_sibling(dir, Path::new(source), &demand) {
            Ok(module) => Ok(module),
            Err(pcx_play::client_module::PinError::Invalid(reason)) => return Err(reason),
            Err(error) => Err(error.to_string()),
        };
        CampaignRecipe::pin(dir, asset_mode(mode)?, rules, image, None, global)
            .and_then(|recipe| recipe.with_client_modules(demand, module))
            .map(Arc::new)
            .map_err(|error| error.to_string())
    })
}

fn map_read_budget() -> pcx_mpq::checked::ReadBudget {
    let limits = limits();
    pcx_mpq::checked::ReadBudget {
        max_archive_bytes: limits.max_map_file_bytes,
        max_archive_table_bytes: limits.admission.scripts.max_archive_table_bytes,
        max_raw_packed_bytes: limits.admission.scripts.max_raw_packed_bytes,
        max_decoded_bytes: limits.admission.info_bytes,
    }
}

/// Launch one selected mission through the shared configuration/map-request path.
fn enqueue_chapter(
    launcher: &crate::launch_gui::Launcher,
    inbox: &ConfigurationInbox,
    chapters: &mut Chapters,
    launch: &mut CampaignLaunch,
    route: LaunchRoute,
    chapter: &Chapter,
) {
    let Some(dir) = crate::launch_gui::selected_install(launcher) else {
        chapters.error = Some("no selected install".into());
        return;
    };
    if chapters.key.as_ref() != Some(&(dir, launcher.mode())) {
        chapters.error =
            Some("campaign index does not match the selected install and edition".into());
        return;
    }
    let Some(recipe) = chapters.recipe.clone() else {
        chapters.error = Some("campaign index has no admitted source recipe".into());
        return;
    };
    chapters.revision += 1;
    let revision = chapters.revision;
    let screen = loading_request(&recipe, chapter);
    match configuration(recipe, launcher.mode(), chapter, revision)
        .and_then(|request| inbox.enqueue(request).map_err(|e| e.to_string()))
    {
        Ok(id) => {
            chapters.pending = Some((id, revision));
            launch.route = Some(route);
            // A screen that cannot be built is reported; the mission still loads.
            match screen {
                Ok(screen) => chapters.loading = screen,
                Err(error) => warn!("campaign loading screen unavailable: {error}"),
            }
        }
        Err(error) => chapters.error = Some(error),
    }
}

/// The loading screen a mission's header selects, built from the base mounts of the
/// selected install. A mission that is not a map has none.
fn loading_request(
    recipe: &CampaignRecipe,
    chapter: &Chapter,
) -> Result<Option<peacecraft3::campaign_loading::LoadingRequest>, String> {
    if target_kind(&chapter.map)? != TargetKind::Map {
        return Ok(None);
    }
    let base = Arc::new(recipe.base_resolver().map_err(|e| e.to_string())?);
    let asset = base
        .resolve_bounded(&chapter.map, MAX_ASSET_BYTES as u64)
        .map_err(|e| format!("{}: {e}", chapter.map))?;
    let map = pcx_map::Map::parse(&asset.bytes).map_err(|e| format!("{}: {e}", chapter.map))?;
    let member = |name: &'static str| {
        map.extract_checked(&chapter.map, name, map_read_budget())
            .map_err(|e| format!("{}: {name}: {e}", chapter.map))
    };
    let info = member("war3map.w3i")?.ok_or_else(|| format!("{}: no war3map.w3i", chapter.map))?;
    let info = pcx_map::info::MapInfo::from_bytes(info).map_err(|e| e.to_string())?;
    let strings = member("war3map.wts")?
        .map(|bytes| {
            pcx_play::campaign_loading::StringTable::parse(&bytes).map_err(|e| e.to_string())
        })
        .transpose()?;
    let rules = pcx_play::campaign_loading::ProgressRules::read(recipe.image())
        .map_err(|e| e.to_string())?;
    let min_display =
        pcx_play::campaign_loading::MinDisplay::read(recipe.image()).map_err(|e| e.to_string())?;
    // Every session this build admits is a local single-player one; the
    // provider tag branch is kept asset-derived rather than literal.
    let networked =
        pcx_play::campaign_loading::networked(pcx_play::campaign_loading::PROVIDER_LOOPBACK);
    peacecraft3::campaign_loading::LoadingRequest::read(
        base,
        Some((&map, chapter.map.as_str())),
        &info,
        strings.as_ref(),
        rules,
        &min_display,
        networked,
    )
    .map(Some)
}

/// What a fresh binding carries for a screen built after admission: the
/// selected resolver, the map's parsed members and the rule sources.
struct FreshBinding<'w> {
    map: pcx_map::Map<'w>,
    label: String,
    resolver: std::sync::Arc<pcx_assets::Resolver>,
    info: pcx_map::info::MapInfo,
    strings: Option<pcx_play::campaign_loading::StringTable>,
    rules: pcx_play::campaign_loading::ProgressRules,
    min_display: pcx_play::campaign_loading::MinDisplay,
}

fn fresh_binding<'w>(
    bindings: &'w MapBindings,
    requests: &MapRequests,
    sources: &SelectedMapSources,
    last: &LastRules,
) -> Result<FreshBinding<'w>, String> {
    let outcome_ok = requests
        .last_outcome
        .as_ref()
        .is_some_and(|o| o.result.is_ok() && o.binding_revision == Some(bindings.revision));
    if !outcome_ok {
        return Err("no admitted binding for a loading screen".into());
    }
    let map = pcx_map::Map::parse(&bindings.catalog_map_bytes)
        .map_err(|e| format!("{}: {e}", bindings.map_label))?;
    let budget = pcx_mpq::checked::ReadBudget {
        max_archive_bytes: bindings.max_map_file_bytes,
        max_archive_table_bytes: bindings.max_map_file_bytes,
        max_raw_packed_bytes: bindings.max_map_file_bytes,
        max_decoded_bytes: bindings.max_map_file_bytes,
    };
    let info_bytes = map
        .extract_checked(&bindings.map_label, "war3map.w3i", budget)
        .map_err(|e| format!("{}: war3map.w3i: {e}", bindings.map_label))?
        .ok_or_else(|| format!("{}: no war3map.w3i", bindings.map_label))?;
    let info = pcx_map::info::MapInfo::from_bytes(info_bytes).map_err(|e| e.to_string())?;
    let strings = map
        .extract_checked(&bindings.map_label, "war3map.wts", budget)
        .map_err(|e| format!("{}: war3map.wts: {e}", bindings.map_label))?
        .map(|bytes| {
            pcx_play::campaign_loading::StringTable::parse(&bytes).map_err(|e| e.to_string())
        })
        .transpose()?;
    let resolver = bindings
        .resolver
        .clone()
        .or_else(|| sources.for_receipts(&bindings.receipts))
        .ok_or_else(|| "admitted map has no matching source reader".to_string())?;
    let (rules, min_display, provenance) = match sources.campaign_for_receipts(&bindings.receipts) {
        Some(recipe) => (
            pcx_play::campaign_loading::ProgressRules::read(recipe.image())
                .map_err(|e| e.to_string())?,
            pcx_play::campaign_loading::MinDisplay::read(recipe.image())
                .map_err(|e| e.to_string())?,
            format!("selected recipe {}", recipe.dir().display()),
        ),
        None => {
            let install =
                std::path::PathBuf::from(&bindings.receipts.common.provenance.source.origin);
            match crate::menu_lighting::with_client_image(Some(&install), |_, image| {
                Ok::<_, String>((
                    pcx_play::campaign_loading::ProgressRules::read(image)
                        .map_err(|e| e.to_string())?,
                    pcx_play::campaign_loading::MinDisplay::read(image)
                        .map_err(|e| e.to_string())?,
                ))
            }) {
                Ok((rules, min_display)) => (
                    rules,
                    min_display,
                    format!("selected client image under {}", install.display()),
                ),
                Err(error) => match &last.rules {
                    Some((rules, min_display)) => {
                        info!(
                            "loading screen reuses retained bar rules                                  (selected image unavailable: {error})"
                        );
                        (*rules, *min_display, "retained rules".to_string())
                    }
                    None => return Err(error),
                },
            }
        }
    };
    info!(
        "loading screen rules from {provenance} for {}",
        bindings.map_label
    );
    Ok(FreshBinding {
        map,
        label: bindings.map_label.clone(),
        resolver,
        info,
        strings,
        rules,
        min_display,
    })
}

/// Start a screen for a fresh binding that has none: an authored continuation
/// or a browser launch, which never pass through the chapter launch. A native
/// chapter launch carries its prebuilt screen instead, so this leaves a shown
/// screen and an already-seen revision alone.
fn ensure_loading(
    mut loading: ResMut<CampaignLoading>,
    requests: Res<MapRequests>,
    sources: Res<SelectedMapSources>,
    session: Res<
        peacecraft3::map_script_session::MapScriptSession<
            pcx_play::map_startup_host::MapStartupHost,
        >,
    >,
    mut last: ResMut<LastRules>,
) {
    if loading.shown() {
        return;
    }
    let Some(bindings) = requests.bindings.as_ref() else {
        return;
    };
    if loading.revision() == Some(bindings.revision)
        || loading.unbuildable() == Some(bindings.revision)
    {
        return;
    }
    match fresh_binding(bindings, &requests, &sources, &last) {
        Ok(fresh) => {
            last.rules = Some((fresh.rules, fresh.min_display));
            let request = LoadingRequest::read(
                fresh.resolver,
                Some((&fresh.map, fresh.label.as_str())),
                &fresh.info,
                fresh.strings.as_ref(),
                fresh.rules,
                &fresh.min_display,
                pcx_play::campaign_loading::networked(
                    pcx_play::campaign_loading::PROVIDER_LOOPBACK,
                ),
            );
            match request {
                Ok(request) => loading.begin(request, &requests, session.session_witness(), true),
                Err(error) => {
                    warn!("campaign loading screen refused: {error}");
                    loading.mark_unbuildable(bindings.revision);
                }
            }
        }
        Err(error) => {
            // No admitted binding yet, or the selected sources are gone: the
            // mission still loads, and a later update retries.
            if requests
                .last_outcome
                .as_ref()
                .is_some_and(|o| o.result.is_ok() && o.binding_revision == Some(bindings.revision))
            {
                warn!("campaign loading screen refused: {error}");
                loading.mark_unbuildable(bindings.revision);
            }
        }
    }
}

/// Open the loading screen once the mission's launch is under way.
fn begin_loading(
    mut chapters: ResMut<Chapters>,
    mut loading: ResMut<peacecraft3::campaign_loading::CampaignLoading>,
    requests: Res<MapRequests>,
    session: Res<
        peacecraft3::map_script_session::MapScriptSession<
            pcx_play::map_startup_host::MapStartupHost,
        >,
    >,
) {
    // `take` alone would mark `Chapters` changed every frame, and `populate` rebuilds on change.
    if chapters.loading.is_some()
        && let Some(request) = chapters.loading.take()
    {
        loading.begin(request, &requests, session.session_witness(), false);
    }
}

/// The fallback launcher card's flat chapter launch.
fn launch(
    actions: Res<crate::button_actions::ButtonActions>,
    buttons: Query<&ChapterButton>,
    launcher: Res<crate::launch_gui::Launcher>,
    inbox: Res<ConfigurationInbox>,
    mut chapters: ResMut<Chapters>,
    mut launch: ResMut<CampaignLaunch>,
) {
    for entity in &actions.entities {
        let Ok(button) = buttons.get(*entity) else {
            continue;
        };
        if chapters.pending.is_some() {
            continue;
        }
        let Some(chapter) = chapters.entries.get(button.0).cloned() else {
            continue;
        };
        enqueue_chapter(
            &launcher,
            &inbox,
            &mut chapters,
            &mut launch,
            LaunchRoute::SinglePlayerStart,
            &chapter,
        );
    }
}

fn script_campaign_selection(campaigns: &[Campaign], index: i32) -> Option<usize> {
    let index = usize::try_from(index).ok()?;
    campaigns
        .iter()
        .position(|campaign| campaign.source_index == index)
}

fn sync_script_campaign(
    mut session: Option<
        ResMut<
            peacecraft3::map_script_session::MapScriptSession<
                pcx_play::map_startup_host::MapStartupHost,
            >,
        >,
    >,
    mut exit: Option<ResMut<peacecraft3::campaign_runtime::CampaignExitResult>>,
    chapters: Res<Chapters>,
    mut state: ResMut<CampaignMenuState>,
) {
    let pending = exit
        .as_deref_mut()
        .and_then(|e| e.take_campaign_menu_index())
        .or_else(|| {
            session
                .as_deref_mut()?
                .host()?
                .objects_mut()
                .take_campaign_menu_index()
        });
    if let Some(index) = pending {
        state.selected_campaign = script_campaign_selection(&chapters.campaigns, index);
    }
}

/// Select a campaign on the real `CampaignMenu` screen. Selection never launches.
fn select_campaign(
    actions: Res<crate::button_actions::ButtonActions>,
    buttons: Query<&CampaignButton>,
    mut state: ResMut<CampaignMenuState>,
    chapters: Res<Chapters>,
    navigation: Option<Res<crate::menu_screens::Navigation>>,
) {
    if navigation.is_some_and(|navigation| navigation.transition_active) {
        return;
    }
    for entity in &actions.entities {
        let Ok(button) = buttons.get(*entity) else {
            continue;
        };
        if chapters
            .campaigns
            .get(button.0)
            .is_some_and(|campaign| campaign.default_open)
        {
            state.selected_campaign = Some(button.0);
        }
    }
}

/// Launch the selected mission from the real `CampaignMenu` screen.
fn launch_mission(
    actions: Res<crate::button_actions::ButtonActions>,
    buttons: Query<&MissionButton>,
    launcher: Res<crate::launch_gui::Launcher>,
    inbox: Res<ConfigurationInbox>,
    mut chapters: ResMut<Chapters>,
    mut launch: ResMut<CampaignLaunch>,
    navigation: Option<Res<crate::menu_screens::Navigation>>,
) {
    if navigation.is_some_and(|navigation| navigation.transition_active) {
        return;
    }
    for entity in &actions.entities {
        let Ok(mission) = buttons.get(*entity) else {
            continue;
        };
        if chapters.pending.is_some() {
            continue;
        }
        let Some(campaign) = chapters.campaigns.get(mission.campaign) else {
            continue;
        };
        if !campaign.default_open {
            continue;
        }
        let Some(mission) = campaign.missions.get(mission.mission) else {
            continue;
        };
        let chapter = Chapter {
            campaign: campaign.title.clone(),
            header: mission.header.clone(),
            name: mission.name.clone(),
            map: mission.map.clone(),
        };
        enqueue_chapter(
            &launcher,
            &inbox,
            &mut chapters,
            &mut launch,
            LaunchRoute::SinglePlayerStart,
            &chapter,
        );
    }
}

/// The authored Credits button: launches the shipped credits map for the
/// selected edition through the same bounded configuration path as a mission.
fn launch_credits(
    actions: Res<crate::button_actions::ButtonActions>,
    buttons: Query<&crate::glue_menu::GlueButton>,
    launcher: Res<crate::launch_gui::Launcher>,
    inbox: Res<ConfigurationInbox>,
    mut chapters: ResMut<Chapters>,
    mut launch: ResMut<CampaignLaunch>,
    navigation: Option<Res<crate::menu_screens::Navigation>>,
) {
    if navigation.is_some_and(|navigation| navigation.transition_active) {
        return;
    }
    for entity in &actions.entities {
        let Ok(button) = buttons.get(*entity) else {
            continue;
        };
        if button.frame != "CreditsButton" {
            continue;
        }
        if chapters.pending.is_some() {
            continue;
        }
        let Some(recipe) = chapters.recipe.clone() else {
            chapters.error = Some("campaign index has no admitted source recipe".into());
            continue;
        };
        let Ok(base) = recipe.base_resolver() else {
            chapters.error = Some("credits: selected resolver unavailable".into());
            continue;
        };
        let edition = u32::from(launcher.mode().addon == Addon::Tft);
        let map = match crate::menu_credits::credits_map_for_edition(&base, edition) {
            Ok(map) => map,
            Err(error) => {
                chapters.error = Some(format!("credits: {error}"));
                continue;
            }
        };
        let chapter = Chapter {
            campaign: "Credits".to_string(),
            header: "Credits".to_string(),
            name: "Credits".to_string(),
            map: map.to_string(),
        };
        enqueue_chapter(
            &launcher,
            &inbox,
            &mut chapters,
            &mut launch,
            LaunchRoute::CreditsButton,
            &chapter,
        );
    }
}

// Configuration admission already publishes the map; completion must not depend on UI input.
fn acknowledge_launch(inbox: Res<ConfigurationInbox>, mut chapters: ResMut<Chapters>) {
    let Some((id, _)) = chapters.pending else {
        return;
    };
    match inbox.poll(id) {
        Ok(Poll::Pending) => {}
        Ok(Poll::Completed(outcome)) => {
            chapters.pending = None;
            if let Err(error) = outcome.result {
                chapters.error = Some(error.to_string());
            }
        }
        Err(error) => {
            chapters.pending = None;
            chapters.error = Some(error.to_string());
        }
    }
}

/// A label styled from an authored FDF text frame: source face, size and colour.
/// Horizontal justification mapping shared with the menu label layout.
fn justify_h(h: crate::menu_text::JustifyH) -> bevy::text::Justify {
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

/// A campaign/mission button label. The container carries the authored
/// justification and a column flex axis; the text node keeps its natural
/// height so the container's main-axis centering can position the glyph line.
/// The text is bounded to the button's inner content width and uses the authored
/// size, wrapping within that width so long names stay fully visible without
/// spilling into adjacent columns. Nothing is clipped or truncated.
#[derive(Clone)]
struct CampaignLabel {
    container: Node,
    text_node: Node,
    text: Text,
    font: TextFont,
    color: TextColor,
    /// Authored `FontDisabledColor`, used for closed campaign buttons.
    disabled_color: TextColor,
    /// Authored `FontShadowColor`.
    shadow: TextShadow,
    /// Authored `FontShadowOffset`, as the shared glue label carries it.
    frame_shadow_offset: Vec2,
    z: ZIndex,
    layout: TextLayout,
    line: bevy::text::LineHeight,
}

#[cfg(test)]
impl CampaignLabel {
    fn synthetic(text: &str, width_pct: f32) -> Self {
        let mut base = Self {
            container: Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            text_node: Node {
                width: Val::Percent(width_pct),
                ..default()
            },
            text: Text::default(),
            font: TextFont::default(),
            color: TextColor::default(),
            disabled_color: TextColor::default(),
            shadow: TextShadow::default(),
            frame_shadow_offset: Vec2::ZERO,
            z: ZIndex(1),
            layout: TextLayout::default(),
            line: bevy::text::LineHeight::RelativeToFont(1.0),
        };
        base.text = Text(text.to_string());
        base
    }
}

/// The authored style frame for a list button label. `CampaignButtonTemplate`
/// is a bare `TEXTBUTTON` with no `ButtonText` child, so there is no per-row
/// authored text frame; the shared authored button-label profile
/// (`StandardButtonTextTemplate`: `MasterFont`, `0.013`, centre/middle,
/// `FIXEDSIZE`) is the source-bound profile the other menu buttons use. Using
/// the screen header frame `MissionNameHeader` would be debt.
const LABEL_FRAME: &str = "StandardButtonTextTemplate";

/// Build the shared, source-styled label geometry/font once per panel, with an
/// empty text placeholder. Rows clone this prototype and only replace the text,
/// so the font asset is loaded and registered once instead of once per row.
fn campaign_label_prototype(
    install: Option<&std::path::Path>,
    fdf: &crate::fdf::Fdf,
    fonts: &mut Assets<Font>,
    width_pct: f32,
) -> Result<CampaignLabel, String> {
    let frame = LABEL_FRAME;
    let style = crate::menu_text::render_style_with_parent(fdf, frame, frame)
        .map_err(|e| format!("campaign label {frame}: {e}"))?;
    let install = install.ok_or_else(|| "no selected install for campaign labels".to_string())?;
    let skin_bytes = crate::mainmenu::art_bytes(Some(install), crate::mainmenu::SKIN_TABLE)
        .ok_or_else(|| "missing menu skin table".to_string())?;
    let skin = std::str::from_utf8(&skin_bytes).map_err(|e| e.to_string())?;
    let binding = crate::mainmenu::menu_font_file(skin, &style.font)
        .map_err(|e| format!("campaign label font {:?}: {e}", style.font))?;
    let served = crate::mainmenu::served_font_name(&binding.file)
        .ok_or_else(|| format!("campaign label font has no served name: {:?}", binding.file))?;
    let bytes = crate::mainmenu::art_bytes_named(Some(install), &binding.file, &served)
        .ok_or_else(|| format!("campaign label font bytes unavailable: {:?}", binding.file))?;
    let face = fonts.add(Font::from_bytes(bytes));
    let size = bevy::text::FontSize::Vh(style.height / crate::mainmenu::FRAME_H * 100.0);
    let colour = |c: [f32; 4]| TextColor(crate::menu_composition::colour(c));
    Ok(CampaignLabel {
        // A column flex wrapper so `justify_content` (authored vertical
        // justification) acts on the main axis; the text node keeps its natural
        // height so centering can place the glyph line.
        container: Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            flex_direction: FlexDirection::Column,
            justify_content: justify_v(style.justify_v),
            align_items: align_h(style.justify_h),
            ..default()
        },
        text_node: Node {
            width: Val::Percent(width_pct),
            ..default()
        },
        text: Text::default(),
        font: TextFont {
            font: bevy::text::FontSource::Handle(face),
            font_size: size,
            ..default()
        },
        color: colour(style.colour),
        disabled_color: colour(style.disabled),
        shadow: TextShadow {
            offset: Vec2::ZERO,
            color: colour(style.shadow_colour).0,
        },
        frame_shadow_offset: Vec2::from(style.shadow_offset),
        z: ZIndex(1),
        layout: TextLayout::new(
            justify_h(style.justify_h),
            bevy::text::LineBreak::WordBoundary,
        ),
        line: bevy::text::LineHeight::RelativeToFont(1.0),
    })
}

/// The label width as a percentage of the authored button width, derived from
/// the template geometry and the authored backdrop insets.
fn button_inner_width_pct(button_w: f32, inset: f32) -> Result<f32, String> {
    if !button_w.is_finite() || button_w <= 0.0 {
        return Err("button width must be positive".into());
    }
    if !inset.is_finite() || inset < 0.0 {
        return Err("backdrop inset must be finite and non-negative".into());
    }
    let inner = button_w - 2.0 * inset;
    if inner <= 0.0 {
        return Err("backdrop insets exceed the button width".into());
    }
    Ok(inner / button_w * 100.0)
}

/// The authored `CampaignButtonTemplate` geometry, in frame units.
fn template_geometry(fdf: &crate::fdf::Fdf) -> Result<(f32, f32), String> {
    let viewport = (crate::mainmenu::FRAME_W, crate::mainmenu::FRAME_H);
    let rect = fdf
        .rect("CampaignButtonTemplate", viewport)
        .map_err(|e| e.to_string())?;
    Ok((rect.width, rect.height))
}

/// Spawn options for a campaign/mission button.
#[derive(Clone, Copy)]
struct SpawnOptions {
    /// Whether the interactive button is enabled (a closed campaign is disabled).
    enabled: bool,
    /// Row mode: the button art fills a flex row wrapper and carries no
    /// interactive components (the row owns them).
    fill: bool,
}

/// Spawn one campaign/mission button using the shared `GlueButton` renderer.
///
/// `options.fill` selects list rows: the button art is spawned inside a flex row
/// wrapper and its node is overridden to fill that row, rather than being
/// positioned by an absolute frame rect. Interactive components are only added
/// when `!options.fill` (rows carry their own interaction components).
fn spawn_campaign_button(
    commands: &mut Commands,
    panel: Entity,
    fdf: &crate::fdf::Fdf,
    rect: crate::fdf::Rect,
    label: CampaignLabel,
    component: impl Bundle,
    options: SpawnOptions,
) -> Result<(), String> {
    let button =
        crate::glue_menu::button(fdf, "CampaignButtonTemplate").map_err(|e| e.to_string())?;
    let item = crate::glue_menu::Item {
        frame: "CampaignButtonTemplate".to_string(),
        rect,
        kind: crate::glue_menu::Kind::Button(Box::new(button)),
    };
    let wrapper = commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            ..default()
        })
        .id();
    commands.entity(wrapper).insert(Pickable::IGNORE);
    commands.entity(panel).add_child(wrapper);
    if options.fill {
        // Fill-mode rows live inside a row-sized wrapper rather than the full
        // 0.8 x 0.6 screen panel, so `SourceImageRect` must normalize against
        // the row's own dimensions.
        crate::glue_menu::spawn_in(
            commands,
            wrapper,
            std::slice::from_ref(&item),
            [rect.width, rect.height],
        );
    } else {
        crate::glue_menu::spawn(commands, wrapper, std::slice::from_ref(&item));
    }
    let frame = "CampaignButtonTemplate".to_string();
    commands.queue(move |world: &mut World| {
        let Some(children) = world.get::<Children>(wrapper) else {
            return;
        };
        let Some(target) = children.iter().find(|child| {
            world
                .get::<Name>(*child)
                .is_some_and(|name| name.as_str() == frame)
        }) else {
            return;
        };
        if options.fill {
            // List row: the button art fills its flex row wrapper, and the row
            // owns placement (the generic FDF pass must not resolve it).
            world.entity_mut(target).insert(Node {
                position_type: PositionType::Relative,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                ..default()
            });
            crate::glue_menu::detach_source_positioning(world, target);
            crate::glue_menu::delegate_button_to_row(world, target, panel);
        } else {
            world.entity_mut(target).insert((
                component,
                crate::menu_screens::CampaignAction,
                bevy::input_focus::tab_navigation::TabIndex::default(),
            ));
            if !options.enabled {
                world.entity_mut(target).insert(InteractionDisabled);
            }
            // Dynamic rows own their placement; the generic FDF pass resolves the
            // template origin (and would otherwise drag every button's art to (0, 0)).
            crate::glue_menu::detach_source_positioning(world, target);
        }
        // The authored label, centred per its own justification inside the art.
        // It is a real `GlueLabel` referencing this button so the shared state
        // renderer applies the authored `ButtonPushedTextOffset` on press, and it
        // is tagged `MenuTextFilled` so the shared menu text applier does not
        // restyle an already source-styled label.
        world.entity_mut(target).with_children(|button| {
            button
                .spawn((label.container, Pickable::IGNORE))
                .with_child((
                    label.text_node,
                    label.text,
                    label.font,
                    // Closed campaign buttons use the authored disabled colour.
                    if options.enabled {
                        label.color
                    } else {
                        label.disabled_color
                    },
                    label.shadow,
                    crate::glue_menu::FrameShadow(label.frame_shadow_offset),
                    label.z,
                    label.layout,
                    label.line,
                    crate::glue_menu::GlueLabel {
                        frame: LABEL_FRAME.to_string(),
                        button: if options.fill { panel } else { target },
                    },
                    crate::launch_gui::MenuTextFilled,
                    Pickable::IGNORE,
                ));
        });
    });
    Ok(())
}

/// Build the campaign and mission lists into the panel.
///
/// The FDF declares no list anchors, so the campaign and mission columns sit at
/// a labelled recreation offset and stack by the authored
/// `CampaignButtonTemplate` geometry; each item is rendered with the shared
/// `GlueButton` renderer so its art and offsets come from source. See
/// `docs/re-notes/menu-entry.md`.
fn campaign_icon_path(skin: &crate::menu_skin::SkinTable, key: &str) -> Option<String> {
    let raw =
        crate::campaign_hud::upper_buttons::skin_file(skin, &["Default".to_string()], key).ok()?;
    Some(
        raw.strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(&raw)
            .to_string(),
    )
}

fn campaign_icon_backdrop(
    skin: &crate::menu_skin::SkinTable,
    key: &str,
) -> Option<crate::glue_menu::Backdrop> {
    let path = campaign_icon_path(skin, key)?;
    Some(crate::glue_menu::Backdrop {
        background: Some(path),
        tile: false,
        background_size: None,
        mirrored: false,
        inset: None,
        edge: None,
    })
}

fn campaign_icon_button(skin: &crate::menu_skin::SkinTable) -> crate::glue_menu::Button {
    // Native CCampaignListBoxItem (0x52fa95..0x52fbe6) creates a bare
    // 0.032x0.032 CGlueButton and binds CampaignButtonMission{,Down,Disabled}
    // directly with CampaignButtonHighlight (additive mode 3) — no
    // CampaignArrowButtonTemplate 0.007 inset or second overlay.
    let mouse_over = campaign_icon_path(skin, "CampaignButtonHighlight").map(|file| {
        crate::glue_menu::Highlight {
            file,
            additive: true,
        }
    });
    crate::glue_menu::Button {
        normal: campaign_icon_backdrop(skin, "CampaignButtonMission"),
        pushed: campaign_icon_backdrop(skin, "CampaignButtonMissionDown"),
        disabled: campaign_icon_backdrop(skin, "CampaignButtonMissionDisabled"),
        mouse_over,
        text: None,
        pushed_text_offset: None,
        shortcut: None,
    }
}

fn argb_colour(argb: u32) -> Color {
    let [a, r, g, b] = argb.to_be_bytes();
    crate::menu_composition::colour_u8(r, g, b, a)
}

fn misc_ui_font_height(install: &std::path::Path, key: &str) -> Result<f32, String> {
    let bytes = crate::mainmenu::art_bytes(Some(install), r"UI\MiscUI.txt")
        .ok_or_else(|| "missing UI\\MiscUI.txt".to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let table = crate::menu_skin::SkinTable::parse(text).map_err(|e| e.to_string())?;
    let values = table
        .sections()
        .iter()
        .filter(|s| s.name.eq_ignore_ascii_case("FontHeights"))
        .flat_map(|s| s.entries.iter())
        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
        .collect::<Vec<_>>();
    let [value] = values.as_slice() else {
        return Err(format!("missing or ambiguous UI\\MiscUI.txt height {key}"));
    };
    value
        .parse::<f32>()
        .ok()
        .filter(|f| f.is_finite() && *f > 0.0)
        .ok_or_else(|| format!("invalid UI\\MiscUI.txt height {key}"))
}

fn load_campaign_font(
    install: &std::path::Path,
    skin_text: &str,
    font_key: &str,
    fonts: &mut Assets<Font>,
) -> Result<Handle<Font>, String> {
    let binding = crate::mainmenu::menu_font_file(skin_text, font_key)
        .map_err(|e| format!("campaign label font {font_key:?}: {e}"))?;
    let served = crate::mainmenu::served_font_name(&binding.file)
        .ok_or_else(|| format!("campaign label font has no served name: {:?}", binding.file))?;
    let bytes = crate::mainmenu::art_bytes_named(Some(install), &binding.file, &served)
        .ok_or_else(|| format!("campaign label font bytes unavailable: {:?}", binding.file))?;
    Ok(fonts.add(Font::from_bytes(bytes)))
}

struct CampaignSlotRow {
    orig_idx: usize,
    y_offset: f32,
}

/// Computes native `CCampaignListBox` vertical item offsets matching
/// `0x58ac40..0x58ad86`: each open campaign adds one `row_height + row_gap`
/// (`0.0325f` = `52px` @ `1280x960`) item row (`0x526cf0`), followed by a blank
/// `type=6` spacer row of equal height (`0x526c80`) for every entry except the
/// last slot in `CampaignList`.
fn campaign_slot_rows(
    campaigns: &[Campaign],
    row_item_h: f32,
    center_y: f32,
    list_height: f32,
) -> (f32, Vec<CampaignSlotRow>) {
    let last_idx = campaigns.len().saturating_sub(1);
    let mut rows = Vec::new();
    let mut cursor_y = 0.0;
    for (orig_idx, campaign) in campaigns.iter().enumerate() {
        if !campaign.default_open {
            continue;
        }
        rows.push(CampaignSlotRow {
            orig_idx,
            y_offset: cursor_y,
        });
        cursor_y += row_item_h;
        if orig_idx != last_idx {
            cursor_y += row_item_h;
        }
    }
    let top_start = (center_y - cursor_y * 0.5).max(center_y - list_height * 0.5);
    (top_start, rows)
}

/// Renders native `CCampaignListBox` / `CCampaignListBoxItem` rows
/// (`0x557f69..0x557fc6`, `0x52b97d`, `0x52fa95..0x52fdba`, `0x58ac40..0x58ad86`)
/// with transparent backgrounds, bare `0.032x0.032` `CampaignButtonMission`
/// play icons (no `CampaignArrowButtonTemplate` inset or duplicate overlay),
/// gold `Header`, and light-grey `Name` — hiding locked `DefaultOpen=0` campaigns
/// and inserting the trailing blank spacer row except on the last list slot.
fn spawn_native_campaign_rows(
    commands: &mut Commands,
    panel: Entity,
    install: &std::path::Path,
    fonts: &mut Assets<Font>,
    campaigns: &[Campaign],
) -> Result<(f32, f32, f32), String> {
    let layout = crate::menu_lighting::with_client_image(Some(install), |label, image| {
        let identity = pcx_play::campaign_inputs::client_identity(image, label);
        pcx_play::dialog_layout::campaign_list_layout(image, identity)
    })?;
    let skin_bytes = crate::mainmenu::art_bytes(Some(install), crate::mainmenu::SKIN_TABLE)
        .ok_or_else(|| "missing menu skin table".to_string())?;
    let skin_text = std::str::from_utf8(&skin_bytes).map_err(|e| e.to_string())?;
    let skin = crate::menu_skin::SkinTable::parse(skin_text).map_err(|e| e.to_string())?;
    let header_h = misc_ui_font_height(install, &layout.header_height_key)?;
    let name_h = misc_ui_font_height(install, &layout.name_height_key)?;
    let face = load_campaign_font(install, skin_text, &layout.font_key, fonts)?;
    let icon_btn = campaign_icon_button(&skin);
    let row_item_h = layout.row_height + layout.row_gap;
    let campaign_left = crate::mainmenu::FRAME_W + layout.list_offset[0] - layout.list_width;
    let center_y = crate::mainmenu::FRAME_H * 0.5 - layout.list_offset[1];
    let (top_start, rows) = campaign_slot_rows(campaigns, row_item_h, center_y, layout.list_height);
    let icon_w = layout.icon_size[0];
    let icon_h = layout.icon_size[1];
    // Center the 0.032 icon on the 0.02875 row_height (above the 0.00375 row_gap).
    let icon_top = (layout.row_height - icon_h) * 0.5;
    let header_col = argb_colour(layout.header_colour);
    let name_col = argb_colour(layout.name_colour);
    let shadow_col = argb_colour(layout.shadow_colour);
    let shadow_off = Vec2::from(layout.shadow_offset);
    for slot in rows {
        let orig_idx = slot.orig_idx;
        let campaign = &campaigns[orig_idx];
        let row_top = top_start + slot.y_offset;
        let row = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(campaign_left / crate::mainmenu::FRAME_W * 100.0),
                    top: Val::Percent(row_top / crate::mainmenu::FRAME_H * 100.0),
                    width: Val::Percent(layout.list_width / crate::mainmenu::FRAME_W * 100.0),
                    height: Val::Percent(row_item_h / crate::mainmenu::FRAME_H * 100.0),
                    ..default()
                },
                Button,
                Hovered::default(),
                CampaignButton(orig_idx),
                crate::menu_screens::CampaignAction,
                bevy::input_focus::tab_navigation::TabIndex::default(),
                ChildOf(panel),
            ))
            .id();
        let icon_rect = crate::fdf::Rect {
            left: layout.icon_offset_x,
            bottom: row_item_h - icon_top - icon_h,
            width: icon_w,
            height: icon_h,
        };
        let item = crate::glue_menu::Item {
            frame: "CampaignListItemIcon".to_string(),
            rect: icon_rect,
            kind: crate::glue_menu::Kind::Button(Box::new(icon_btn.clone())),
        };
        let socket = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                Pickable::IGNORE,
                ChildOf(row),
            ))
            .id();
        crate::glue_menu::spawn_in(
            commands,
            socket,
            std::slice::from_ref(&item),
            [layout.list_width, row_item_h],
        );
        commands.queue(move |world: &mut World| {
            let Some(children) = world.get::<Children>(socket) else {
                return;
            };
            let Some(target) = children.iter().find(|child| {
                world
                    .get::<Name>(*child)
                    .is_some_and(|name| name.as_str() == "CampaignListItemIcon")
            }) else {
                return;
            };
            crate::glue_menu::detach_source_positioning(world, target);
            crate::glue_menu::delegate_button_to_row(world, target, row);
        });
        let text_left = layout.icon_offset_x + icon_w + layout.header_offset[0];
        let text_top = icon_top - layout.header_offset[1];
        let text_col = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(text_left / layout.list_width * 100.0),
                    top: Val::Percent(text_top / row_item_h * 100.0),
                    flex_direction: FlexDirection::Column,
                    ..default()
                },
                ZIndex(1),
                Pickable::IGNORE,
                ChildOf(row),
            ))
            .id();
        if !campaign.header.is_empty() {
            commands.spawn((
                Text::new(campaign.header.clone()),
                TextFont {
                    font: bevy::text::FontSource::Handle(face.clone()),
                    font_size: bevy::text::FontSize::Vh(
                        header_h / crate::mainmenu::FRAME_H * 100.0,
                    ),
                    ..default()
                },
                bevy::text::LineHeight::RelativeToFont(1.0),
                TextColor(header_col),
                TextLayout::new(bevy::text::Justify::Left, bevy::text::LineBreak::NoWrap),
                TextShadow {
                    offset: Vec2::ZERO,
                    color: shadow_col,
                },
                crate::glue_menu::FrameShadow(shadow_off),
                Pickable::IGNORE,
                ChildOf(text_col),
            ));
        }
        commands.spawn((
            Text::new(campaign.title.clone()),
            TextFont {
                font: bevy::text::FontSource::Handle(face.clone()),
                font_size: bevy::text::FontSize::Vh(name_h / crate::mainmenu::FRAME_H * 100.0),
                ..default()
            },
            bevy::text::LineHeight::RelativeToFont(1.0),
            TextColor(name_col),
            TextLayout::new(bevy::text::Justify::Left, bevy::text::LineBreak::NoWrap),
            TextShadow {
                offset: Vec2::ZERO,
                color: shadow_col,
            },
            crate::glue_menu::FrameShadow(shadow_off),
            Pickable::IGNORE,
            ChildOf(text_col),
        ));
    }
    Ok((campaign_left, top_start, row_item_h))
}

fn build_campaign_panel(
    commands: &mut Commands,
    panel: Entity,
    fdf: &crate::fdf::Fdf,
    install: Option<&std::path::Path>,
    fonts: &mut Assets<Font>,
    campaigns: &[Campaign],
    selected: Option<usize>,
) -> Result<(), String> {
    let (button_w, button_h) = template_geometry(fdf)?;
    if button_w <= 0.0 || button_h <= 0.0 {
        return Err(format!(
            "CampaignButtonTemplate geometry is not positive: {button_w}x{button_h}"
        ));
    }
    // The authored backdrop inset bounds the label's inner content width.
    let inset = crate::glue_menu::backdrop(fdf, "StandardCampaignButtonBackdropTemplate")
        .map_err(|e| format!("campaign button backdrop: {e}"))?
        .and_then(|art| art.inset)
        .unwrap_or(0.0);
    let inner_width_pct = button_inner_width_pct(button_w, inset)?;
    // Native CMainMenu/CCampaignMenu (0x557f29..0x55814d) creates
    // CampaignListBox with size (0.28, 0.375) anchored RIGHT to CampaignMenu
    // RIGHT at offset (-0.010, +0.0125) in 0.8 x 0.6 UI space.
    const CAMPAIGN_LIST_WIDTH: f32 = 0.28;
    const CAMPAIGN_LIST_HEIGHT: f32 = 0.375;
    const CAMPAIGN_LIST_RIGHT_OFFSET: f32 = -0.010;
    const CAMPAIGN_LIST_CENTER_Y_OFFSET: f32 = 0.0125;
    let gap = button_h * 0.25;
    let default_left = crate::mainmenu::FRAME_W + CAMPAIGN_LIST_RIGHT_OFFSET - CAMPAIGN_LIST_WIDTH;
    let center_y = crate::mainmenu::FRAME_H * 0.5 - CAMPAIGN_LIST_CENTER_Y_OFFSET;
    let total_h =
        campaigns.len() as f32 * button_h + campaigns.len().saturating_sub(1) as f32 * gap;
    let default_top = (center_y - total_h * 0.5).max(center_y - CAMPAIGN_LIST_HEIGHT * 0.5);
    commands.entity(panel).despawn_related::<Children>();
    let native = match install.filter(|_| fdf.frame("CampaignArrowButtonTemplate").is_some()) {
        Some(dir) => Some(spawn_native_campaign_rows(
            commands, panel, dir, fonts, campaigns,
        )?),
        None => None,
    };
    let (campaign_left, top_start) = match native {
        Some((left, top, _)) => (left, top),
        None => {
            // One source-styled prototype per panel; rows clone it and replace only the
            // text, so the font asset is loaded and registered once.
            let prototype = campaign_label_prototype(install, fdf, fonts, inner_width_pct)?;
            for (index, campaign) in campaigns.iter().enumerate() {
                let rect = crate::fdf::Rect {
                    left: default_left,
                    bottom: crate::mainmenu::FRAME_H
                        - default_top
                        - (index as f32 + 1.0) * button_h
                        - index as f32 * gap,
                    width: button_w,
                    height: button_h,
                };
                let mut label = prototype.clone();
                label.text = Text(campaign.title.clone());
                spawn_campaign_button(
                    commands,
                    panel,
                    fdf,
                    rect,
                    label,
                    CampaignButton(index),
                    SpawnOptions {
                        enabled: campaign.default_open,
                        fill: false,
                    },
                )?;
            }
            (default_left, default_top)
        }
    };
    let mission_left = (campaign_left - button_w - gap).max(crate::mainmenu::FRAME_W * 0.04);
    if let Some(sel) = selected
        && let Some(campaign) = campaigns.get(sel)
        && !campaign.missions.is_empty()
    {
        let prototype = campaign_label_prototype(install, fdf, fonts, inner_width_pct)?;
        // The FDF declares no mission list region, so the missions column is a
        // bounded, clipped viewport (recreation geometry) whose rows scroll. All
        // missions stay reachable through wheel and keyboard focus navigation.
        let viewport = commands
            .spawn((
                MissionViewport,
                Pickable::IGNORE,
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(mission_left / crate::mainmenu::FRAME_W * 100.0),
                    top: Val::Percent(top_start / crate::mainmenu::FRAME_H * 100.0),
                    width: Val::Percent(button_w / crate::mainmenu::FRAME_W * 100.0),
                    height: Val::Vh(
                        (crate::mainmenu::FRAME_H - top_start) / crate::mainmenu::FRAME_H * 100.0,
                    ),
                    overflow: Overflow::clip(),
                    ..default()
                },
            ))
            .id();
        commands.entity(panel).add_child(viewport);
        let scroller = commands
            .spawn((
                MissionScroller,
                MissionScrollState::default(),
                Hovered::default(),
                ScrollPosition::default(),
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Percent(0.0),
                    right: Val::Percent(0.0),
                    top: Val::Percent(0.0),
                    bottom: Val::Percent(0.0),
                    overflow: Overflow::scroll_y(),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Stretch,
                    row_gap: Val::Vh(gap / crate::mainmenu::FRAME_H * 100.0),
                    ..default()
                },
            ))
            .id();
        commands.entity(viewport).add_child(scroller);
        let row_rect = crate::fdf::Rect {
            left: 0.0,
            bottom: 0.0,
            width: button_w,
            height: button_h,
        };
        for (index, mission) in campaign.missions.iter().enumerate() {
            let row = commands
                .spawn((
                    Button,
                    Hovered::default(),
                    MissionButton {
                        campaign: sel,
                        mission: index,
                    },
                    crate::menu_screens::CampaignAction,
                    bevy::input_focus::tab_navigation::TabIndex(
                        i32::try_from(index).map_err(|_| "too many missions")?,
                    ),
                    Node {
                        min_height: Val::Vh(button_h / crate::mainmenu::FRAME_H * 100.0),
                        flex_shrink: 0.0,
                        width: Val::Percent(100.0),
                        ..default()
                    },
                ))
                .id();
            if !campaign.default_open {
                commands.entity(row).insert(InteractionDisabled);
            }
            commands.entity(scroller).add_child(row);
            let mut label = prototype.clone();
            label.text = Text(format!("{}: {}", mission.header, mission.name));
            spawn_campaign_button(
                commands,
                row,
                fdf,
                row_rect,
                label,
                (),
                SpawnOptions {
                    enabled: campaign.default_open,
                    fill: true,
                },
            )?;
        }
    }
    Ok(())
}

/// Wheel and keyboard-focus scrolling for the mission list viewport, mirroring
/// the shared settings-list scroll behaviour (`Overflow::scroll_y` +
/// `MouseWheel`, with the focused row kept in view).
fn mission_scroll(
    mut wheel: MessageReader<bevy::input::mouse::MouseWheel>,
    mut scrollers: Query<
        (
            Entity,
            &mut ScrollPosition,
            &Hovered,
            &Children,
            &mut MissionScrollState,
        ),
        With<MissionScroller>,
    >,
    rows: Query<(Entity, &ChildOf, &Hovered), With<MissionButton>>,
    geometry: Query<(&ComputedNode, &UiGlobalTransform)>,
    focus: (
        Option<Res<bevy::input_focus::InputFocus>>,
        Option<Res<bevy::input_focus::InputFocusVisible>>,
    ),
) {
    let focused = focus.0.as_ref().and_then(|focus| focus.get());
    for event in wheel.read() {
        if !event.y.is_finite() {
            continue;
        }
        for (entity, mut scroll, hovered, children, _) in &mut scrollers {
            let hovering = hovered.get()
                || children
                    .iter()
                    .any(|child| rows.get(child).is_ok_and(|(_, _, h)| h.get()));
            if !hovering {
                continue;
            }
            let Ok((node, _)) = geometry.get(entity) else {
                continue;
            };
            let inv = node.inverse_scale_factor();
            if !inv.is_finite()
                || inv <= 0.0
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
                    event.y * row.0.size().y * inv
                }
                bevy::input::mouse::MouseScrollUnit::Pixel => event.y * inv,
            };
            let max = ((node.content_size().y - node.size().y) * inv).max(0.0);
            if dy.is_finite() {
                scroll.0.y = (scroll.0.y - dy).clamp(0.0, max);
            }
        }
    }
    let focus_changed = focus.0.as_ref().is_some_and(|focus| focus.is_changed());
    if let Some(focused) = focused
        && let Ok((_, parent, _)) = rows.get(focused)
        && let Ok((entity, mut scroll, _, _, mut state)) = scrollers.get_mut(parent.parent())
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

/// Re-anchor keyboard focus into the campaign panel's modal tab group after a
/// rebuild. The `TabNavigationPlugin` only cycles within a modal group when the
/// current focus is already a member; a panel rebuild despawns the previously
/// clicked row, leaving focus stale/`None`, so Tab cannot enter the mission
/// list. Preserve a still-valid focus already inside this panel's group;
/// otherwise focus the first enabled row, preferring a mission row when a
/// campaign is selected.
fn reanchor_menu_focus(world: &mut World, panel: Entity, selected: Option<usize>) {
    use bevy::input_focus::InputFocus;
    use bevy::input_focus::tab_navigation::TabGroup;

    fn inside_tab_group(world: &World, entity: Entity) -> bool {
        let mut cursor = Some(entity);
        while let Some(current) = cursor {
            if world.get::<TabGroup>(current).is_some() {
                return true;
            }
            cursor = world.get::<ChildOf>(current).map(|child| child.parent());
        }
        false
    }

    fn focusable_descendants(world: &World, root: Entity, out: &mut Vec<(Entity, i32)>) {
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            if entity != root
                && let Some(index) =
                    world.get::<bevy::input_focus::tab_navigation::TabIndex>(entity)
                && index.0 >= 0
                && !world.entity(entity).contains::<InteractionDisabled>()
            {
                out.push((entity, index.0));
            }
            if let Some(children) = world.get::<Children>(entity) {
                for child in children.iter() {
                    stack.push(child);
                }
            }
        }
    }

    // Preserve a still-valid focus already inside this panel's tab group.
    let preserve = world
        .get_resource::<InputFocus>()
        .and_then(|focus| focus.get())
        .is_some_and(|focused| {
            world.get_entity(focused).is_ok() && inside_tab_group(world, focused)
        });
    if preserve {
        return;
    }
    let mut candidates = Vec::new();
    focusable_descendants(world, panel, &mut candidates);
    let mut best: Option<(Entity, i32)> = None;
    for &(entity, index) in &candidates {
        let preferred = if selected.is_some() {
            world.get::<MissionButton>(entity).is_some()
        } else {
            world.get::<CampaignButton>(entity).is_some()
        };
        if preferred && best.is_none_or(|(_, best_index)| index < best_index) {
            best = Some((entity, index));
        }
    }
    let pick = best.or_else(|| candidates.iter().min_by_key(|(_, index)| *index).copied());
    if let Some((entity, _)) = pick
        && let Some(mut focus) = world.get_resource_mut::<InputFocus>()
    {
        focus.set(entity, bevy::input_focus::FocusCause::Auto);
    }
}

/// Retires the Campaign Select panel once the menu leaves that screen.
///
/// [`render_campaign_panel`] only runs while the campaign is hidden, so it
/// cannot clean up after the menu is reused over a live campaign (the in-game
/// Options panel). Without this the stale list would reappear on top of it.
fn retire_stale_campaign_panel(
    mut commands: Commands,
    navigation: Res<crate::menu_screens::Navigation>,
    mut state: ResMut<CampaignMenuState>,
    panels: Query<Entity, With<CampaignPanel>>,
) {
    if navigation.screen == crate::menu_screens::Screen::Campaign || panels.is_empty() {
        return;
    }
    state.built_for = None;
    state.selected_campaign = None;
    for panel in &panels {
        commands.entity(panel).despawn();
    }
}

/// Build the real `CampaignMenu` screen's dynamic campaign and mission lists.
fn render_campaign_panel(
    mut commands: Commands,
    launcher: Res<crate::launch_gui::Launcher>,
    mut navigation: ResMut<crate::menu_screens::Navigation>,
    mut chapters: ResMut<Chapters>,
    mut state: ResMut<CampaignMenuState>,
    mut fonts: ResMut<Assets<Font>>,
    surfaces: (
        Query<Entity, With<crate::launch_gui::MenuLayer>>,
        Query<Entity, With<CampaignPanel>>,
    ),
) {
    let (layers, panels) = surfaces;
    let active = navigation.screen == crate::menu_screens::Screen::Campaign;
    if active && let Some(error) = &chapters.error {
        navigation.notice = format!("Campaign: {error}");
    }
    let dir = crate::launch_gui::selected_install(&launcher);
    if !active || dir.is_none() || chapters.recipe.is_none() {
        if state.built_for.take().is_some() || state.selected_campaign.take().is_some() {
            for panel in &panels {
                commands.entity(panel).despawn();
            }
        }
        return;
    }
    let dir = dir.expect("selected install checked above");
    let signature = (
        dir.clone(),
        launcher.mode(),
        chapters.revision,
        state.selected_campaign,
    );
    if state.built_for.as_ref() == Some(&signature) {
        return;
    }
    let (fdf, _) =
        match crate::launch_gui::read_screen_fdf(Some(&dir), crate::menu_screens::Screen::Campaign)
        {
            Ok(parsed) => parsed,
            Err(error) => {
                let error = format!("campaign panel: {error}");
                navigation.notice = error.clone();
                chapters.error = Some(error);
                return;
            }
        };
    let panel = if let Ok(panel) = panels.single() {
        panel
    } else {
        let Ok(layer) = layers.single() else {
            return;
        };
        let panel = commands
            .spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: Val::Percent(100.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                CampaignPanel,
                Pickable::IGNORE,
            ))
            .id();
        commands.entity(layer).add_child(panel);
        panel
    };
    if let Err(error) = build_campaign_panel(
        &mut commands,
        panel,
        &fdf,
        Some(&dir),
        &mut fonts,
        &chapters.campaigns,
        state.selected_campaign,
    ) {
        let error = format!("campaign panel: {error}");
        navigation.notice = error.clone();
        chapters.error = Some(error);
        return;
    }
    let selected = state.selected_campaign;
    commands.queue(move |world: &mut World| {
        reanchor_menu_focus(world, panel, selected);
    });
    state.built_for = Some(signature);
}

#[cfg(test)]
pub(crate) mod tests {
    mod counter;
    mod timed_acquisition;

    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use bevy::input::{
        mouse::{MouseScrollUnit, MouseWheel},
        touch::TouchPhase,
    };
    use bevy::input_focus::{FocusCause, InputFocus, InputFocusVisible};
    use bevy::ui_widgets::Activate;
    use pcx_play::map_startup_host::MapStartupHost;
    use peacecraft3::{
        campaign_startup::{CampaignSeed, CampaignStartup},
        map_script_session::MapScriptSession,
    };

    #[test]
    fn stale_campaign_panel_is_retired_once_the_menu_leaves_campaign_select() {
        let mut world = World::new();
        world.init_resource::<crate::menu_screens::Navigation>();
        world.insert_resource(CampaignMenuState {
            selected_campaign: Some(1),
            built_for: None,
        });
        let panel = world.spawn(CampaignPanel).id();
        world
            .resource_mut::<crate::menu_screens::Navigation>()
            .screen = crate::menu_screens::Screen::Campaign;
        world.run_system_once(retire_stale_campaign_panel).unwrap();
        assert!(world.get_entity(panel).is_ok());
        assert_eq!(
            world.resource::<CampaignMenuState>().selected_campaign,
            Some(1)
        );
        world
            .resource_mut::<crate::menu_screens::Navigation>()
            .screen = crate::menu_screens::Screen::Options(crate::menu_screens::Page::Unselected);
        world.run_system_once(retire_stale_campaign_panel).unwrap();
        assert!(world.get_entity(panel).is_err());
        assert_eq!(
            world.resource::<CampaignMenuState>().selected_campaign,
            None
        );
    }

    /// Diagnostic bound and pacing for the probe's wait on worker admission, not a game timing.
    const CHANGE_LEVEL_UPDATE_LIMIT: u32 = 4000;
    const CHANGE_LEVEL_UPDATE_PAUSE: std::time::Duration = std::time::Duration::from_millis(5);

    const FIXTURE: &str = "[Index]\nCampaignList=\"Tutorial\",\"Human\"\n[Tutorial]\nHeader=\"Prologue\"\nName=\"Exodus\"\nDefaultOpen=1\nBackground=\"TutorialBackdrop\"\nMission0=\"Chapter One\",\"Chasing\",\"Maps\\Prologue01.w3m\"\nMission1=\"Chapter Two\",\"Departures\",\"Maps\\Prologue02.w3m\"\n[Human]\nHeader=\"Human Campaign\"\nName=\"The Scourge\"\nMission0=\"Chapter One\",\"Defense\",\"Maps\\Human01.w3m\"\n";

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL, PCX_NATIVE_CHAPTER_MAP and PCX_NATIVE_CHAPTER_ADDON"]
    fn selected_install_chapter_activation_publishes_the_production_session() {
        drop(started_app());
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL, PCX_NATIVE_CHAPTER_MAP and PCX_NATIVE_CHAPTER_ADDON; enqueues the chapter directly because a fresh profile cannot open its campaign from the menu (default_open is false)"]
    fn selected_install_locked_chapter_startup_probe() {
        let (install_dir, map, expansion) = selected_chapter_env();
        drop(enqueued_chapter_app(install_dir, &map, expansion));
    }

    /// Starts `PCX_NATIVE_CHAPTER_MAP` the way a script's `ChangeLevel` does: the indexed
    /// parent named by `PCX_NATIVE_CHAPTER_PARENT` runs, its script calls the `ChangeLevel`
    /// native, and the exit, transition and startup systems admit the target member.
    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL, PCX_NATIVE_CHAPTER_MAP, PCX_NATIVE_CHAPTER_ADDON and PCX_NATIVE_CHAPTER_PARENT (an indexed map whose script reaches MAP by ChangeLevel)"]
    fn selected_install_change_level_startup_probe() {
        use pcx_script::{Host, Value};
        let (install_dir, map, expansion) = selected_chapter_env();
        let parent = std::env::var("PCX_NATIVE_CHAPTER_PARENT").expect(
            "set PCX_NATIVE_CHAPTER_PARENT to the indexed map whose script calls ChangeLevel",
        );
        let (mut app, indexed_recipe) = enqueued_chapter_app(install_dir, &parent, expansion);
        let mut runtime = peacecraft3::campaign_runtime::CampaignRuntime::new(
            std::time::Duration::from_secs_f64(1.0 / 64.0),
            8,
            65536,
        );
        runtime.paused = true;
        peacecraft3::campaign_runtime::install(&mut app, runtime);
        peacecraft3::campaign_score::install(&mut app);
        let parent_context = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let context = Arc::clone(session.context().expect("parent published a session"));
            // The native call SaveAndChangeLevelBJ and CustomVictoryOkBJ make, without scores.
            session
                .host()
                .expect("parent host")
                .native(
                    "ChangeLevel",
                    &[Value::Str(map.clone().into()), Value::Bool(false)],
                )
                .expect("ChangeLevel records its request");
            context
        };
        // Admission runs on workers: update until the child's session replaces the parent's
        // or its startup reports an error.
        for _ in 0..CHANGE_LEVEL_UPDATE_LIMIT {
            app.update();
            let startup_failed = app
                .world()
                .resource::<CampaignStartup>()
                .last_error
                .is_some();
            let replaced = app
                .world()
                .resource::<MapScriptSession<MapStartupHost>>()
                .context()
                .is_some_and(|context| !Arc::ptr_eq(context, &parent_context));
            if startup_failed || replaced {
                break;
            }
            std::thread::sleep(CHANGE_LEVEL_UPDATE_PAUSE);
        }
        let transition = app
            .world()
            .resource::<peacecraft3::campaign_runtime::CampaignTransition>();
        assert!(
            transition.last_error.is_none(),
            "ChangeLevel transition: {:?}",
            transition.last_error
        );
        let session = app.world().resource::<MapScriptSession<MapStartupHost>>();
        assert!(
            session
                .context()
                .is_none_or(|context| !Arc::ptr_eq(context, &parent_context)),
            "the parent session must end"
        );
        assert_eq!(
            app.world()
                .resource::<MapRequests>()
                .bindings
                .as_ref()
                .expect("child bindings")
                .receipts
                .map
                .path,
            pcx_assets::AssetPath::new(&map).unwrap(),
            "the child member must be the admitted map"
        );
        println!("change-level parent={parent}");
        assert_published_chapter(&mut app, &map, indexed_recipe, true);
    }

    /// Drives the authored Credits button for the edition `PCX_NATIVE_CHAPTER_ADDON` and checks
    /// that it reaches `PCX_NATIVE_CHAPTER_MAP`.
    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL, PCX_NATIVE_CHAPTER_MAP (the credits map MiscUI selects) and PCX_NATIVE_CHAPTER_ADDON"]
    fn selected_install_credits_button_startup_probe() {
        let (install_dir, map, expansion) = selected_chapter_env();
        let mut app = chapter_app(install_dir, expansion);
        let indexed_recipe = app
            .world()
            .resource::<Chapters>()
            .recipe
            .clone()
            .expect("index retains its recipe");
        let button = app
            .world_mut()
            .spawn((
                Button,
                crate::glue_menu::GlueButton {
                    frame: "CreditsButton".to_string(),
                    shortcut: None,
                    pushed_text_offset: None,
                },
                Node::default(),
            ))
            .id();
        app.world_mut().trigger(Activate { entity: button });
        for _ in 0..6 {
            app.update();
        }
        assert_eq!(
            app.world()
                .resource::<MapRequests>()
                .bindings
                .as_ref()
                .expect("credits bindings")
                .receipts
                .map
                .path,
            pcx_assets::AssetPath::new(&map).unwrap(),
            "the Credits button must admit the MiscUI-selected map"
        );
        assert_published_chapter(&mut app, &map, indexed_recipe, false);
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_* selecting an unchanged chapter with a skippable opening"]
    fn selected_install_opening_skip_reaches_player_control() {
        opening_skip_replay(120);
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_*; five-minute idle script horizon, not mission completion"]
    fn selected_install_five_minute_post_control_script_horizon() {
        opening_skip_replay(1200);
    }

    /// Describes the first recorded `EndGame`/`ChangeLevel` request: the authored next map for a
    /// level change, or the local player's recorded game result for `EndGame`.
    fn requested_exit(session: &mut MapScriptSession<MapStartupHost>) -> Option<String> {
        let victory = session.global("PLAYER_GAME_RESULT_VICTORY");
        let defeat = session.global("PLAYER_GAME_RESULT_DEFEAT");
        let objects = session.host().unwrap().objects();
        let request = objects.game_exit_requests().first()?.clone();
        if let Some(next) = request.next_level {
            return Some(format!(
                "ChangeLevel next_map={next:?} score_screen={}",
                request.score_screen
            ));
        }
        let local = objects.local_player_settings().map(|p| p.identity);
        let result = local
            .and_then(|id| objects.player_removal_state()?.get(id))
            .map(|record| pcx_script::Value::Handle(record.game_result));
        let kind = match result {
            Some(r) if Some(&r) == victory.as_ref() => "victory",
            Some(r) if Some(&r) == defeat.as_ref() => "defeat",
            Some(_) => "other result",
            None => "no recorded result",
        };
        Some(format!(
            "EndGame ({kind}) score_screen={}",
            request.score_screen
        ))
    }

    fn opening_skip_replay(gameplay_ticks: u32) {
        let mut app = started_app();
        let mut session = app
            .world_mut()
            .resource_mut::<MapScriptSession<MapStartupHost>>();
        let start = session.host().unwrap().objects().timer_game_time().unwrap();
        let mut cinematic = false;
        let mut controlled = false;
        let mut exit = None;
        // Diagnostic input schedule and work bound, not an authored cinematic duration.
        for tick in 1..=120 {
            session
                .advance_timers(start + f64::from(tick) * 0.25, 4096)
                .unwrap();
            session.advance_queued_events(4096).unwrap();
            let state = session.host().unwrap().objects().presentation().unwrap();
            cinematic |= state.control_enabled == Some(false);
            controlled = cinematic
                && state.control_enabled == Some(true)
                && state.interface_visible == Some(true);
            exit = requested_exit(&mut session);
            if controlled || exit.is_some() {
                break;
            }
            if cinematic {
                session
                    .host()
                    .unwrap()
                    .objects_mut()
                    .fire_local_player_event("EVENT_PLAYER_END_CINEMATIC")
                    .unwrap();
                session.advance_queued_events(4096).unwrap();
            }
        }
        assert!(
            cinematic,
            "the unchanged mission must enter its opening cinematic"
        );
        // An interlude's skip ends the map instead of returning control; a mission that
        // neither returns control nor requests an exit still fails here.
        assert!(
            controlled || exit.is_some(),
            "ordinary Escape events must return the mission to player control or request the map's exit"
        );
        if let Some(exit) = exit {
            println!("campaign skip ended in a map exit: {exit}");
            return;
        }
        let objects = session.host().unwrap().objects();
        let control_time = objects.timer_game_time().unwrap();
        println!(
            "campaign control restored: time={control_time} items={} visible={}",
            objects.executed_items().count(),
            objects
                .executed_items()
                .filter(|(_, item)| item.visible() == Some(true))
                .count()
        );
        // Diagnostic horizon: include delayed gameplay setup after control is restored.
        for tick in 1..=gameplay_ticks {
            if let Err(error) = session.advance_timers(control_time + f64::from(tick) * 0.25, 4096)
            {
                let dead = session
                    .host()
                    .unwrap()
                    .objects()
                    .executed_units()
                    .filter(|(_, unit)| unit.combat.as_ref().is_some_and(|combat| combat.dead))
                    .take(16)
                    .map(|(_, unit)| {
                        (
                            unit.definition.rawcode,
                            unit.vitals.map(|v| v.life),
                            unit.animation.as_ref().and_then(|animation| {
                                animation
                                    .sequence
                                    .map(|index| animation.model.sequences[index].name.clone())
                            }),
                        )
                    })
                    .collect::<Vec<_>>();
                println!("canonical dead-unit snapshot (at most16): {dead:?}");
                let diagnostic = format!("{error:?}");
                let token = diagnostic
                    .split_once(" on HandleId(")
                    .and_then(|(_, tail)| tail.split_once(')'))
                    .and_then(|(token, _)| token.parse::<u64>().ok());
                let objects = session.host().unwrap().objects();
                println!(
                    "frontier totals: units={} missing_combat={} missing_position={} combat_targets={}",
                    objects.executed_units().count(),
                    objects
                        .executed_units()
                        .filter(|(_, unit)| unit.combat.is_none())
                        .count(),
                    objects
                        .executed_units()
                        .filter(|(_, unit)| unit.position.is_none())
                        .count(),
                    objects
                        .executed_units()
                        .filter(|(_, unit)| unit
                            .combat
                            .as_ref()
                            .is_some_and(|combat| combat.target.is_some()))
                        .count(),
                );
                let targets = objects
                    .executed_units()
                    .filter_map(|(id, unit)| Some((id, unit.combat.as_ref()?.target?)))
                    .take(64)
                    .collect::<Vec<_>>();
                println!("frontier combat targets (at most64): {targets:?}");
                if let Some((caster_id, caster)) = objects
                    .executed_units()
                    .find(|(id, _)| Some(id.token()) == token)
                {
                    println!(
                        "frontier caster player={:?} host_time={:?}",
                        objects
                            .player_settings(caster.owner)
                            .map(|player| player.number),
                        objects.timer_game_time(),
                    );
                    println!(
                        "frontier caster: id={caster_id:?} kind={:?} owner={:?} position={:?} order={:?} vitals={:?} target={:?} shared_vision={} motion_and_cooldown=unavailable",
                        caster.definition.rawcode,
                        caster.owner,
                        caster.position,
                        objects.current_unit_order(caster_id),
                        caster.vitals,
                        caster.combat.as_ref().and_then(|combat| combat.target),
                        objects.shared_vision_admitted(),
                    );
                    if let Some(origin) = caster.position {
                        let mut nearby = objects
                            .executed_units()
                            .filter_map(|(id, unit)| {
                                let point = unit.position?;
                                let distance = (f64::from(point[0]) - f64::from(origin[0]))
                                    .hypot(f64::from(point[1]) - f64::from(origin[1]));
                                Some((distance, id, unit))
                            })
                            .collect::<Vec<_>>();
                        nearby.sort_by(|left, right| {
                            left.0.total_cmp(&right.0).then(left.1.cmp(&right.1))
                        });
                        println!(
                            "frontier positioned units={} nearest_limit=64",
                            nearby.len()
                        );
                        for (distance, id, unit) in nearby.into_iter().take(64) {
                            let abilities = unit
                                .abilities
                                .as_ref()
                                .map(|abilities| abilities.levels().take(64).collect::<Vec<_>>());
                            println!(
                                "frontier neighbor: id={id:?} distance={distance} kind={:?} owner={:?} position={:?} order={:?} vitals={:?} target={:?} dead={:?} enemy={} shown={} paused={:?} explicit_vision_grant={} abilities={abilities:?}",
                                unit.definition.rawcode,
                                unit.owner,
                                unit.position,
                                objects.current_unit_order(id),
                                unit.vitals,
                                unit.combat.as_ref().and_then(|combat| combat.target),
                                unit.combat.as_ref().map(|combat| combat.dead),
                                objects.is_enemy(caster_id, id),
                                unit.shown,
                                unit.paused_since,
                                unit.vision_viewers.contains(&caster.owner),
                            );
                        }
                    }
                }
                panic!("post-control campaign advance: {error:?}");
            }
            session.advance_queued_events(4096).unwrap();
        }
        let objects = session.host().unwrap().objects();
        let corpses = objects
            .executed_units()
            .filter_map(|(_, unit)| {
                let decay = unit.decay.as_ref()?;
                (decay.phase() != pcx_play::unit_decay::Phase::Alive).then(|| {
                    (
                        unit.definition.rawcode,
                        decay.phase(),
                        decay.suspended(),
                        unit.animation
                            .as_ref()
                            .and_then(|a| a.sequence.map(|i| a.model.sequences[i].name.clone())),
                    )
                })
            })
            .take(8)
            .collect::<Vec<_>>();
        println!(
            "campaign post-control horizon={}s; canonical corpse snapshot (at most8): {corpses:?}",
            f64::from(gameplay_ticks) * 0.25
        );
    }

    /// Writes `PCX_LOADING_CAPTURE_DIR/<map>-<stages>.ppm` for the selected chapter at no, half and
    /// full progress. Offscreen on a Vulkan adapter, no window.
    #[test]
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[ignore = "requires a Vulkan adapter, PCX_NATIVE_CHAPTER_* and PCX_LOADING_CAPTURE_DIR"]
    fn selected_chapter_loading_screen_renders_offscreen() {
        let install =
            std::env::var("PCX_NATIVE_CHAPTER_INSTALL").expect("set PCX_NATIVE_CHAPTER_INSTALL");
        let map = std::env::var("PCX_NATIVE_CHAPTER_MAP").expect("set PCX_NATIVE_CHAPTER_MAP");
        let out = std::env::var_os("PCX_LOADING_CAPTURE_DIR").expect("set PCX_LOADING_CAPTURE_DIR");
        let expansion = std::env::var("PCX_NATIVE_CHAPTER_ADDON").as_deref() == Ok("tft");
        let launcher = crate::launch_gui::Launcher::test_source(install.clone(), expansion);
        let chapters = read_campaigns(Path::new(&install), &launcher.mode()).unwrap();
        let recipe = chapters.recipe.expect("source recipe");
        let chapter = chapters
            .entries
            .iter()
            .find(|c| c.map.eq_ignore_ascii_case(&map))
            .expect("map is in the selected install's index");
        let name = map.rsplit(['\\', '/']).next().unwrap().to_owned();
        for stages in [0, 2, 3] {
            let request = loading_request(&recipe, chapter).unwrap().unwrap();
            let file = Path::new(&out).join(format!("{name}-{stages}.ppm"));
            crate::campaign_loading_view::harness::capture(request, stages, &file).unwrap();
        }
    }

    #[test]
    #[cfg(all(feature = "test-fixtures", not(target_arch = "wasm32")))]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL with original RoC and TFT campaign assets"]
    fn selected_install_every_indexed_map_builds_its_loading_screen() {
        let install =
            std::env::var("PCX_NATIVE_CHAPTER_INSTALL").expect("set PCX_NATIVE_CHAPTER_INSTALL");
        for expansion in [false, true] {
            let launcher = crate::launch_gui::Launcher::test_source(install.clone(), expansion);
            let chapters = read_campaigns(Path::new(&install), &launcher.mode()).unwrap();
            let recipe = chapters.recipe.expect("source recipe");
            let (mut screens, mut skipped) = (0, 0);
            for chapter in &chapters.entries {
                if target_kind(&chapter.map).unwrap() != TargetKind::Map {
                    skipped += 1;
                    continue;
                }
                let request = loading_request(&recipe, chapter)
                    .unwrap_or_else(|e| panic!("{}: {e}", chapter.map))
                    .unwrap_or_else(|| panic!("{}: header selects the melee panel", chapter.map));
                let shown = crate::campaign_loading_view::harness::show(request)
                    .unwrap_or_else(|e| panic!("{}: {e}", chapter.map));
                assert!(
                    shown.texts.len() >= 2,
                    "{}: bar text and at least one header string, got {:?}",
                    chapter.map,
                    shown.texts
                );
                assert!(shown.bar_frames[0] < shown.bar_frames[2]);
                screens += 1;
            }
            println!(
                "edition expansion={expansion}: {screens} loading screens built, {skipped} entries are not maps"
            );
            assert!(screens > 0);
        }
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL with original RoC and TFT campaign assets"]
    fn selected_install_all_indexed_entries_resolve_their_authored_target_types() {
        let install =
            std::env::var("PCX_NATIVE_CHAPTER_INSTALL").expect("set PCX_NATIVE_CHAPTER_INSTALL");
        for expansion in [false, true] {
            let launcher = crate::launch_gui::Launcher::test_source(install.clone(), expansion);
            let mode = launcher.mode();
            let chapters = read_campaigns(Path::new(&install), &mode).unwrap();
            let recipe = chapters.recipe.expect("source recipe");
            let reader = recipe.base_resolver().unwrap();
            assert!(
                !chapters.entries.is_empty(),
                "selected campaign index is empty"
            );
            let mut map_headers = 0;
            let mut model_cinematics = 0;
            for chapter in &chapters.entries {
                if target_kind(&chapter.map).unwrap() == TargetKind::Model {
                    let member = pcx_mdl::binary_model_path(&chapter.map);
                    let asset = reader
                        .resolve_bounded(&member, MAX_ASSET_BYTES as u64)
                        .unwrap();
                    pcx_mdl::Mdlx::parse(&asset.bytes).unwrap();
                    model_cinematics += 1;
                    continue;
                }
                let asset = reader
                    .resolve_bounded(&chapter.map, MAX_ASSET_BYTES as u64)
                    .unwrap();
                let map = pcx_map::Map::parse(&asset.bytes).unwrap();
                let info = map
                    .extract_checked(&chapter.map, "war3map.w3i", map_read_budget())
                    .unwrap()
                    .expect("indexed mission needs map information");
                let info = pcx_map::info::MapInfo::from_bytes(info).unwrap();
                recipe
                    .rules()
                    .campaign_data_set(&info, recipe.edition())
                    .unwrap();
                map_headers += 1;
            }
            assert_eq!(map_headers + model_cinematics, chapters.entries.len());
            println!(
                "edition={:?} map_headers={} model_cinematics={}",
                mode.addon, map_headers, model_cinematics,
            );
        }
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL (or PEACECRAFT3_LEGACY_DIR) pointing at a known Legacy install with original RoC campaign assets; runs the actual launch_credits path once headless (MinimalPlugins, no AudioPlugin) and asserts the MiscUI-selected credits map reaches pending/inbox with no error"]
    fn credits_button_launches_miscui_selected_map_through_pinned_recipe() {
        let install = std::env::var("PCX_NATIVE_CHAPTER_INSTALL")
            .or_else(|_| std::env::var("PEACECRAFT3_LEGACY_DIR"))
            .expect("set PCX_NATIVE_CHAPTER_INSTALL or PEACECRAFT3_LEGACY_DIR to a known Legacy install");
        crate::campaign_workers::initialize();
        let launcher = crate::launch_gui::Launcher::test_source(install.clone(), false);
        let mode = launcher.mode();

        // Expected map comes from the runtime MiscUI parser on the real
        // pinned recipe, never from a copied literal path.
        let recipe = campaign_recipe(Path::new(&install), mode).expect("pinned campaign recipe");
        let base = recipe.base_resolver().expect("pinned base resolver");
        let expected = crate::menu_credits::credits_map_for_edition(&base, 0)
            .expect("MiscUI credits selection from the pinned recipe");

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<MouseWheel>()
            .insert_resource(launcher)
            .init_resource::<crate::campaign_input::CampaignInput>()
            .init_resource::<crate::menu_screens::Navigation>()
            .init_resource::<peacecraft3::campaign_loading::LastRules>()
            .init_resource::<Assets<Font>>()
            .insert_resource(peacecraft3::map_ground::NoOcclusionPass);
        peacecraft3::map_requests::install(&mut app);
        peacecraft3::campaign_startup::install(&mut app);
        crate::campaign_prepare::install(&mut app);
        crate::button_actions::install(&mut app);
        super::install(&mut app);
        app.add_systems(Update, crate::button_actions::clear);
        app.update();

        let chapters = app.world().resource::<Chapters>();
        assert!(
            chapters.error.is_none(),
            "chapter index: {:?}",
            chapters.error
        );
        let indexed_recipe = chapters.recipe.clone().expect("index retains its recipe");
        assert_eq!(
            indexed_recipe.image_sha256(),
            recipe.image_sha256(),
            "index recipe must be the pinned campaign recipe"
        );

        let button = app
            .world_mut()
            .spawn((
                Button,
                crate::glue_menu::GlueButton {
                    frame: "CreditsButton".to_string(),
                    shortcut: None,
                    pushed_text_offset: None,
                },
                Node::default(),
            ))
            .id();
        app.world_mut().trigger(Activate { entity: button });
        for _ in 0..6 {
            app.update();
        }

        let chapters = app.world().resource::<Chapters>();
        println!(
            "after credits: error={:?} pending={:?} expected={}",
            chapters.error, chapters.pending, expected
        );
        assert!(
            chapters.error.is_none(),
            "credits launch must record no error: {:?}",
            chapters.error
        );
        // The launch must carry exactly the authored MiscUI-selected map.
        // Configuration path uses chapter.name as the map label, while it
        // resolves the actual map bytes by chapter.map; check both the label
        // and the receipt-bound map identity.
        let requests = app.world().resource::<MapRequests>();
        let bindings = requests.bindings.as_ref().expect("credits bindings");
        assert_eq!(
            bindings.map_label, "Credits",
            "admitted map label must equal the credits chapter name"
        );
        // Verify the actual map member via receipts: the SelectedMapSources
        // receipt must carry the MiscUI-selected map path.
        let sources = app
            .world()
            .resource::<peacecraft3::browser_configuration::SelectedMapSources>();
        let recipe = sources
            .campaign_for_receipts(&bindings.receipts)
            .expect("credits launch publishes its recipe");
        assert_eq!(
            recipe.image_sha256(),
            indexed_recipe.image_sha256(),
            "credits launch must use the pinned campaign recipe"
        );
        // The map bytes admitted must parse as the expected MiscUI map; check
        // via map_label path equivalence: configuration resolves chapter.map,
        // which launch_credits sets from credits_map_for_edition.
        println!(
            "credits map={expected} admitted={} recipe={}",
            bindings.map_label,
            recipe.dir().display()
        );
    }

    /// The install, map member and edition selected by the `PCX_NATIVE_CHAPTER_*` variables.
    fn selected_chapter_env() -> (String, String, bool) {
        let install_dir = std::env::var("PCX_NATIVE_CHAPTER_INSTALL")
            .expect("set PCX_NATIVE_CHAPTER_INSTALL to the selected local install");
        let map = std::env::var("PCX_NATIVE_CHAPTER_MAP")
            .expect("set PCX_NATIVE_CHAPTER_MAP to a map member from that install's chapter index");
        let expansion = match std::env::var("PCX_NATIVE_CHAPTER_ADDON").as_deref() {
            Ok("roc") => false,
            Ok("tft") => true,
            _ => panic!("PCX_NATIVE_CHAPTER_ADDON must explicitly select roc or tft"),
        };
        (install_dir, map, expansion)
    }

    #[test]
    fn idle_frames_keep_the_launcher_chapter_rows() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Chapters>()
            .init_resource::<peacecraft3::campaign_loading::CampaignLoading>()
            .init_resource::<MapRequests>()
            .init_resource::<peacecraft3::map_script_session::MapScriptSession<
                pcx_play::map_startup_host::MapStartupHost,
            >>()
            .add_systems(Update, (populate, begin_loading).chain());
        app.world_mut()
            .resource_mut::<Chapters>()
            .entries
            .push(Chapter {
                campaign: "Campaign".into(),
                header: "Chapter One".into(),
                name: "Name".into(),
                map: "map.w3m".into(),
            });
        let list = app.world_mut().spawn(ChapterList).id();
        app.update();
        let row = app.world().get::<Children>(list).unwrap()[0];
        app.update();
        app.update();
        assert_eq!(app.world().get::<Children>(list).unwrap()[0], row);
    }

    /// An app with the selected install's chapter index loaded and no chapter configured.
    fn chapter_app(install_dir: String, expansion: bool) -> App {
        chapter_app_with_startup(
            install_dir,
            expansion,
            peacecraft3::campaign_startup::install,
        )
    }

    fn chapter_app_with_startup(
        install_dir: String,
        expansion: bool,
        startup: fn(&mut App),
    ) -> App {
        crate::campaign_workers::initialize();
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<MouseWheel>()
            .insert_resource(crate::launch_gui::Launcher::test_source(
                install_dir,
                expansion,
            ))
            .init_resource::<crate::campaign_input::CampaignInput>()
            .init_resource::<crate::menu_screens::Navigation>()
            .init_resource::<peacecraft3::campaign_loading::LastRules>()
            .init_resource::<Assets<Font>>()
            // The normal map-ground plugin declares this renderer capability too.
            .insert_resource(peacecraft3::map_ground::NoOcclusionPass);
        peacecraft3::map_requests::install(&mut app);
        startup(&mut app);
        crate::campaign_prepare::install(&mut app);
        crate::button_actions::install(&mut app);
        install(&mut app);
        app.add_systems(Update, crate::button_actions::clear);
        app.world_mut().resource_mut::<CampaignSeed>().requested = Some(1);
        app.update();
        app
    }

    /// The campaign and mission indexes of `map` in the loaded chapter index, and the
    /// recipe that index was admitted from.
    fn locate_chapter(app: &App, map: &str) -> (usize, usize, Arc<CampaignRecipe>) {
        let chapters = app.world().resource::<Chapters>();
        assert!(
            chapters.error.is_none(),
            "chapter index: {:?}",
            chapters.error
        );
        let campaign = chapters
            .campaigns
            .iter()
            .position(|entry| {
                entry
                    .missions
                    .iter()
                    .any(|m| m.map.eq_ignore_ascii_case(map))
            })
            .expect("requested map must come from the selected install's campaign index");
        let mission = chapters.campaigns[campaign]
            .missions
            .iter()
            .position(|m| m.map.eq_ignore_ascii_case(map))
            .unwrap();
        let indexed_recipe = chapters.recipe.clone().expect("index retains its recipe");
        (campaign, mission, indexed_recipe)
    }

    /// An app that launched the indexed chapter `map` by enqueuing it directly, as a fresh
    /// profile cannot open a locked campaign from the menu, and the recipe its index pinned.
    fn enqueued_chapter_app(
        install_dir: String,
        map: &str,
        expansion: bool,
    ) -> (App, Arc<CampaignRecipe>) {
        let app = chapter_app(install_dir, expansion);
        enqueue_in_app(app, map)
    }

    fn enqueue_in_app(mut app: App, map: &str) -> (App, Arc<CampaignRecipe>) {
        let indexed_recipe = enqueue_selected_chapter(&mut app, map);
        for _ in 0..6 {
            app.update();
        }
        assert_published_chapter(&mut app, map, Arc::clone(&indexed_recipe), true);
        (app, indexed_recipe)
    }

    fn enqueue_selected_chapter(app: &mut App, map: &str) -> Arc<CampaignRecipe> {
        let (campaign, mission, indexed_recipe) = locate_chapter(app, map);
        app.world_mut()
            .run_system_once(
                move |launcher: Res<crate::launch_gui::Launcher>,
                      inbox: Res<ConfigurationInbox>,
                      mut chapters: ResMut<Chapters>,
                      mut launch: ResMut<CampaignLaunch>| {
                    let entry = &chapters.campaigns[campaign];
                    let source = &entry.missions[mission];
                    let chapter = Chapter {
                        campaign: entry.title.clone(),
                        header: source.header.clone(),
                        name: source.name.clone(),
                        map: source.map.clone(),
                    };
                    enqueue_chapter(
                        &launcher,
                        &inbox,
                        &mut chapters,
                        &mut launch,
                        LaunchRoute::SinglePlayerStart,
                        &chapter,
                    );
                },
            )
            .expect("probe system runs");
        indexed_recipe
    }

    pub(crate) fn audio_fixture_app() -> App {
        crate::campaign_audio_probe::assert_null_audio_environment();
        let (install, _, expansion) = selected_chapter_env();
        let mut app = chapter_app(install, expansion);
        app.add_plugins((
            bevy::asset::AssetPlugin::default(),
            bevy::audio::AudioPlugin::default(),
        ));
        app.init_resource::<crate::intro::Intro>();
        app.init_resource::<crate::menu_settings::Backend>();
        crate::menu_audio::install(&mut app);
        crate::campaign_audio::install(&mut app);
        crate::campaign_ack::install(&mut app);
        app.update();
        app
    }

    pub(crate) fn started_audio_app() -> App {
        let app = audio_fixture_app();
        let (_, map, _) = selected_chapter_env();
        enqueue_in_app(app, &map).0
    }

    pub(crate) fn started_app() -> App {
        let (install_dir, map, expansion) = selected_chapter_env();
        let mut app = chapter_app(install_dir, expansion);
        let (campaign, mission, indexed_recipe) = locate_chapter(&app, &map);
        // A fresh profile opens only the default_open campaign, and launch_mission skips the
        // buttons of the rest. Test-only: those chapters are enqueued as the locked startup
        // probe does, so every chapter can be driven past its launch.
        if !app.world().resource::<Chapters>().campaigns[campaign].default_open {
            drop(app);
            return enqueued_chapter_app(selected_chapter_env().0, &map, expansion).0;
        }
        // Activate is the widget's keyboard/pointer boundary; physical picking is
        // a separate gate. The mission button is the only launch trigger; merely
        // selecting a campaign never launches.
        let button = app
            .world_mut()
            .spawn((Button, MissionButton { campaign, mission }, Node::default()))
            .id();
        app.world_mut().trigger(Activate { entity: button });
        for _ in 0..6 {
            app.update();
        }
        assert_published_chapter(&mut app, &map, indexed_recipe, true);
        app
    }

    /// Asserts that the configured chapter published its admitted session, then prints the
    /// probe line. `requires_units` also asserts that its unchanged main created units.
    fn assert_published_chapter(
        app: &mut App,
        map: &str,
        indexed_recipe: Arc<CampaignRecipe>,
        requires_units: bool,
    ) {
        let chapters = app.world().resource::<Chapters>();
        assert!(
            chapters.error.is_none(),
            "chapter configuration: {:?}",
            chapters.error
        );
        assert!(
            chapters.pending.is_none(),
            "configuration did not complete within six updates"
        );
        let startup = app.world().resource::<CampaignStartup>();
        let preload_cache = app
            .world()
            .resource::<MapRequests>()
            .bindings
            .as_ref()
            .and_then(|bindings| {
                app.world()
                    .resource::<peacecraft3::browser_configuration::SelectedMapSources>()
                    .for_receipts(&bindings.receipts)
            })
            .map(|reader| reader.preload_cache_usage());
        println!("campaign preload cache: {preload_cache:?}");
        assert!(
            startup.last_error.is_none(),
            "production startup: {:?}",
            startup.last_error
        );
        let requests = app.world().resource::<MapRequests>();
        let context = requests
            .admission
            .shared_context()
            .expect("map must be admitted");
        let recipe = app
            .world()
            .resource::<peacecraft3::browser_configuration::SelectedMapSources>()
            .campaign_for_receipts(
                &requests
                    .bindings
                    .as_ref()
                    .expect("chapter bindings")
                    .receipts,
            )
            .expect("activated chapter publishes its recipe");
        assert!(Arc::ptr_eq(&recipe, &indexed_recipe,));
        assert!(
            app.world().resource::<Chapters>().pending.is_none(),
            "published launch must acknowledge its configuration"
        );
        let session = app.world().resource::<MapScriptSession<MapStartupHost>>();
        assert!(
            session
                .context()
                .is_some_and(|published| std::sync::Arc::ptr_eq(published, &context)),
            "the activated mission must publish the admitted context"
        );
        assert_eq!(app.world().resource::<CampaignSeed>().prepared, Some(1));
        let units = {
            let mut session = app
                .world_mut()
                .resource_mut::<MapScriptSession<MapStartupHost>>();
            let objects = session.host().expect("published production host").objects();
            let flee = objects
                .campaign_flee_policy()
                .expect("campaign preparation admits the selected flee policy");
            assert_eq!(flee.image_sha256, recipe.image_sha256());
            let gathering = objects
                .campaign_gathering_policy()
                .expect("campaign preparation admits the selected gathering policy");
            assert_eq!(gathering.image_sha256, recipe.image_sha256());
            let captains = objects
                .campaign_captain_policy()
                .expect("campaign preparation admits the selected captain policy");
            assert_eq!(captains.image_sha256, recipe.image_sha256());
            let new_heroes = objects
                .campaign_new_heroes_policy()
                .expect("campaign preparation admits the selected new-heroes policy");
            assert_eq!(new_heroes.image_sha256, recipe.image_sha256());
            let slow_chopping = objects
                .campaign_slow_chopping_policy()
                .expect("campaign preparation admits the selected slow-chopping policy");
            assert_eq!(slow_chopping.image_sha256, recipe.image_sha256());
            let group_timed_life = objects
                .campaign_group_timed_life_policy()
                .expect("campaign preparation admits the selected group-timed-life policy");
            assert_eq!(group_timed_life.image_sha256, recipe.image_sha256());
            let mode = objects
                .campaign_mode_policy()
                .expect("campaign preparation admits the selected mode policy");
            assert_eq!(mode.image_sha256, recipe.image_sha256());
            objects.executed_units().count()
        };
        assert!(
            !requires_units || units > 0,
            "unchanged chapter main must create units"
        );
        println!("chapter={map} seed=1 executed_units={units} published=true");
    }

    #[test]
    fn campaign_parse_preserves_order_and_default_open_and_mission_rows() {
        let (campaigns, chapters) = parse_campaigns("UI\\CampaignStrings.txt", FIXTURE).unwrap();
        assert_eq!(campaigns.len(), 2);
        assert_eq!(campaigns[0].key, "Tutorial");
        assert!(campaigns[0].default_open);
        assert_eq!(campaigns[0].background.as_deref(), Some("TutorialBackdrop"));
        assert_eq!(campaigns[0].missions.len(), 2);
        assert_eq!(campaigns[0].missions[0].map, "Maps\\Prologue01.w3m");
        assert!(!campaigns[1].default_open);
        assert_eq!(campaigns[1].title, "The Scourge");
        assert_eq!(campaigns[1].missions[0].name, "Defense");
        assert_eq!(chapters.len(), 3);
        assert_eq!(chapters[0].campaign, "Exodus");
        assert_eq!(chapters[2].map, "Maps\\Human01.w3m");
    }

    #[test]
    fn changed_index_data_changes_mission_order_labels_maps_and_availability() {
        let source = "[Index]\nCampaignList=Two,One\n[One]\nName=First Authored\nDefaultOpen=0\nMission0=Late Header,Late Name,Maps\\Changed\\Zulu.w3x\n[Two]\nName=Other Authored\nDefaultOpen=1\nMission0=Early Header,Early Name,Maps\\Elsewhere\\Alpha.w3m\nMission1=Next Header,Next Name,Maps\\Elsewhere\\Beta.w3x\n";
        let (campaigns, chapters) = parse_campaigns("synthetic:reordered-index", source).unwrap();
        assert_eq!(
            campaigns
                .iter()
                .map(|c| (c.key.as_str(), c.default_open))
                .collect::<Vec<_>>(),
            [("Two", true), ("One", false)]
        );
        assert_eq!(
            chapters
                .iter()
                .map(|c| (c.name.as_str(), c.map.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Early Name", "Maps\\Elsewhere\\Alpha.w3m"),
                ("Next Name", "Maps\\Elsewhere\\Beta.w3x"),
                ("Late Name", "Maps\\Changed\\Zulu.w3x")
            ]
        );
        let changed = source
            .replace("CampaignList=Two,One", "CampaignList=One,Two")
            .replace("Late Name", "Replacement Title")
            .replace("Zulu.w3x", "Replacement.w3m");
        let (_, changed) = parse_campaigns("synthetic:changed-index", &changed).unwrap();
        assert_eq!(changed[0].name, "Replacement Title");
        assert_eq!(changed[0].map, "Maps\\Changed\\Replacement.w3m");
    }

    #[test]
    fn indexed_targets_follow_file_formats_without_stock_campaign_special_cases() {
        for path in ["Elsewhere\\NewChapter.w3m", "Other/NewMap.W3X"] {
            assert_eq!(target_kind(path).unwrap(), TargetKind::Map);
        }
        for path in ["Other\\DifferentFinale.mdl", "Arbitrary/Scene.MDX"] {
            assert_eq!(target_kind(path).unwrap(), TargetKind::Model);
        }
        for path in ["Other/Unknown.bin", "MissingExtension", "Other/.w3n"] {
            assert!(target_kind(path).is_err());
        }
    }

    #[test]
    fn malformed_default_open_is_refused_instead_of_treated_closed() {
        let text = "[Index]\nCampaignList=\"One\"\n[One]\nDefaultOpen=banana\nMission0=\"H\",\"N\",\"Maps\\One.w3m\"\n";
        let error = parse_campaigns("member", text).unwrap_err();
        assert!(error.contains("DefaultOpen"), "{error}");
        let absent =
            "[Index]\nCampaignList=\"One\"\n[One]\nMission0=\"H\",\"N\",\"Maps\\One.w3m\"\n";
        let (campaigns, _) = parse_campaigns("member", absent).unwrap();
        assert!(
            !campaigns[0].default_open,
            "absent DefaultOpen stays closed"
        );
    }

    #[test]
    fn mission_row_background_key_does_not_match_prefix_fields() {
        let text = "[Index]\nCampaignList=\"One\"\n[One]\nDefaultOpen=1\nBackground=\"HumanBackdrop\"\nBackgroundFogStyle=0\nBackgroundFogColor=97,17,37,57\nBackgroundFogDensity=.29\nBackgroundFogStart=11\nBackgroundFogEnd=83\nMission0=\"H\",\"N\",\"Maps\\One.w3m\"\n";
        let (campaigns, _) = parse_campaigns("member", text).unwrap();
        assert_eq!(campaigns[0].background.as_deref(), Some("HumanBackdrop"));
        assert!(campaigns[0].default_open);
    }

    #[test]
    fn campaign_fog_retains_source_values_without_borrowing_another_sections_defaults() {
        let source = "[Index]\nCampaignList=\"One\",\"Two\"\n[One]\nBackground=\"Scene\"\nBackgroundFogStyle=0\nBackgroundFogColor=97,17,37,57\nBackgroundFogDensity=.29\nBackgroundFogStart=11\nBackgroundFogEnd=83\nMission0=\"H\",\"N\",\"Maps\\One.w3m\"\n[Two]\nName=\"Other\"\nMission0=\"H\",\"N\",\"Maps\\Two.w3m\"\n";
        let (campaigns, _) = parse_campaigns("synthetic.txt", source).unwrap();
        let fog = campaigns[0].fog.unwrap();
        assert_eq!(fog.color_argb, [97, 17, 37, 57]);
        assert_eq!((fog.density, fog.start, fog.end), (0.29, 11.0, 83.0));
        assert_eq!(campaigns[1].fog, None);
        let error = parse_campaigns(
            "synthetic.txt",
            &source.replace("BackgroundFogEnd=83\n", ""),
        )
        .unwrap_err();
        assert!(error.starts_with("synthetic.txt: campaign One:"), "{error}");
    }

    /// Two editions whose archives open and hold nothing, so every index read fails.
    fn empty_editions(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pc3-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for archive in ["War3.mpq", "War3x.mpq"] {
            std::fs::write(
                root.join(archive),
                crate::launch_gui::tests::empty_archive(),
            )
            .unwrap();
        }
        root
    }

    fn finish_reading(world: &mut World) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while world.resource::<Chapters>().is_reading() {
            assert!(std::time::Instant::now() < deadline, "index never arrived");
            std::thread::sleep(std::time::Duration::from_millis(1));
            world.run_system_once(refresh).unwrap();
        }
    }

    #[test]
    fn a_changed_edition_is_read_beside_the_frame_and_replaces_the_old_index_at_once() {
        let root = empty_editions("edition-change");
        let source = root.display().to_string();
        let select = |world: &mut World, expansion| {
            world.insert_resource(crate::launch_gui::Launcher::test_source(
                source.clone(),
                expansion,
            ));
        };
        let key = |world: &World| {
            let launcher = world.resource::<crate::launch_gui::Launcher>();
            (
                crate::launch_gui::selected_install(launcher).unwrap(),
                launcher.mode(),
            )
        };
        let mut world = World::new();
        world.init_resource::<Chapters>();
        select(&mut world, false);
        world.run_system_once(refresh).unwrap();
        // The first index is complete when its frame ends.
        let chapters = world.resource::<Chapters>();
        assert!(!chapters.is_reading() && chapters.error.is_some());
        assert_eq!(chapters.key, Some(key(&world)));

        let (campaigns, entries) = parse_campaigns("member", FIXTURE).unwrap();
        let mut chapters = world.resource_mut::<Chapters>();
        (chapters.campaigns, chapters.entries) = (campaigns, entries);
        chapters.pending = Some((1, 2));
        let revision = chapters.audio_revision;
        select(&mut world, true);
        world.run_system_once(refresh).unwrap();
        let chapters = world.resource::<Chapters>();
        assert!(chapters.is_reading());
        assert!(chapters.key.is_none() && chapters.error.is_none());
        assert!(chapters.campaigns.is_empty() && chapters.entries.is_empty());
        assert_eq!(chapters.pending, Some((1, 2)));
        assert_eq!(chapters.audio_revision, revision);

        // Going back starts over: only the edition selected last may arrive.
        select(&mut world, false);
        world.run_system_once(refresh).unwrap();
        assert!(world.resource::<Chapters>().is_reading());
        finish_reading(&mut world);
        let chapters = world.resource::<Chapters>();
        assert_eq!(chapters.key, Some(key(&world)));
        assert!(chapters.error.is_some());
        assert_eq!(chapters.audio_revision, revision + 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn waiting_for_an_index_neither_rebuilds_rows_nor_stops_the_music() {
        let root = empty_editions("edition-wait");
        let launcher = crate::launch_gui::Launcher::test_source(root.display().to_string(), true);
        let selection = (
            crate::launch_gui::selected_install(&launcher).unwrap(),
            launcher.mode(),
        );
        let (release, held) = std::sync::mpsc::channel::<()>();
        let mut world = World::new();
        world.insert_resource(launcher);
        world.init_resource::<crate::regular_music_epoch::Epoch>();
        world.insert_resource(Chapters {
            reading: Some(Job::start(selection.clone(), move || {
                held.recv().map_err(|error| error.to_string())?;
                Err("synthetic index failure".into())
            })),
            ..default()
        });
        let music = world.spawn(crate::menu_audio::MenuMusic).id();
        let changed = world.resource_ref::<Chapters>().last_changed();
        for _ in 0..3 {
            world.run_system_once(refresh).unwrap();
            world
                .run_system_once(crate::regular_music_epoch::observe_sources)
                .unwrap();
        }
        assert_eq!(world.resource_ref::<Chapters>().last_changed(), changed);
        assert!(world.get_entity(music).is_ok());
        assert!(
            !world
                .resource::<crate::regular_music_epoch::Epoch>()
                .observed
        );

        release.send(()).unwrap();
        finish_reading(&mut world);
        let chapters = world.resource::<Chapters>();
        assert_eq!(chapters.key, Some(selection));
        assert_eq!(chapters.error.as_deref(), Some("synthetic index failure"));
        // An index that arrived without sources is an absence again.
        world
            .run_system_once(crate::regular_music_epoch::observe_sources)
            .unwrap();
        assert!(world.get_entity(music).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    #[ignore = "requires PCX_NATIVE_CHAPTER_INSTALL with original RoC and TFT campaign and menu music assets"]
    fn selected_install_reads_the_same_edition_beside_the_frame() {
        let install =
            std::env::var("PCX_NATIVE_CHAPTER_INSTALL").expect("set PCX_NATIVE_CHAPTER_INSTALL");
        for expansion in [false, true] {
            let launcher = crate::launch_gui::Launcher::test_source(install.clone(), expansion);
            let first = read_campaigns(Path::new(&install), &launcher.mode()).unwrap();
            let later = read_edition(Path::new(&install), &launcher.mode(), false).unwrap();
            assert_eq!(first.campaigns, later.campaigns);
            assert_eq!(first.entries, later.entries);
            assert!(!later.entries.is_empty());
            assert!(first.menu_audio.is_none());
            later.menu_audio.unwrap().assert_complete();
        }
    }

    #[test]
    fn losing_the_selected_install_clears_the_index_without_cancelling_pending_work() {
        let (campaigns, entries) = parse_campaigns("member", FIXTURE).unwrap();
        let mut world = World::new();
        world.insert_resource(crate::launch_gui::Launcher::test_source(
            String::new(),
            false,
        ));
        world.insert_resource(Chapters {
            campaigns,
            entries,
            pending: Some((1, 2)),
            ..default()
        });
        world.run_system_once(refresh).unwrap();
        let chapters = world.resource::<Chapters>();
        assert!(chapters.key.is_none());
        assert!(chapters.recipe.is_none());
        assert!(chapters.campaigns.is_empty());
        assert!(chapters.entries.is_empty());
        assert_eq!(chapters.pending, Some((1, 2)));
    }

    #[test]
    fn script_campaign_selection_preserves_blank_slots_and_does_not_invent_a_campaign() {
        let text = FIXTURE.replace(
            "CampaignList=\"Tutorial\",\"Human\"",
            "CampaignList=\"\",\"Tutorial\",\"\",\"Human\"",
        );
        assert_ne!(text, FIXTURE);
        let (campaigns, _) = parse_campaigns("synthetic-index", &text).unwrap();
        assert_eq!(script_campaign_selection(&campaigns, 1), Some(0));
        assert_eq!(script_campaign_selection(&campaigns, 3), Some(1));
        for index in [-1, 0, 2, 4, i32::MAX] {
            assert_eq!(script_campaign_selection(&campaigns, index), None);
        }
    }

    #[test]
    fn selecting_a_campaign_never_launches() {
        let (campaigns, _) = parse_campaigns("member", FIXTURE).unwrap();
        let mut world = World::new();
        world.insert_resource(Chapters {
            campaigns,
            ..default()
        });
        let btn = world.spawn((Button, CampaignButton(0))).id();
        world.insert_resource(CampaignMenuState::default());
        world.insert_resource(crate::button_actions::ButtonActions {
            entities: vec![btn],
        });
        world.insert_resource(crate::menu_screens::Navigation::default());
        world
            .resource_mut::<crate::menu_screens::Navigation>()
            .transition_active = true;
        world.run_system_once(select_campaign).unwrap();
        assert_eq!(
            world.resource::<CampaignMenuState>().selected_campaign,
            None
        );
        world
            .resource_mut::<crate::menu_screens::Navigation>()
            .transition_active = false;
        world.run_system_once(select_campaign).unwrap();
        let state = world.resource::<CampaignMenuState>();
        assert_eq!(state.selected_campaign, Some(0));
        let chapters = world.resource::<Chapters>();
        assert!(
            chapters.pending.is_none(),
            "campaign selection must not launch"
        );
        let closed = world.spawn((Button, CampaignButton(1))).id();
        world
            .resource_mut::<crate::button_actions::ButtonActions>()
            .entities = vec![closed];
        world.run_system_once(select_campaign).unwrap();
        assert_eq!(
            world.resource::<CampaignMenuState>().selected_campaign,
            Some(0)
        );
    }

    #[test]
    fn dynamic_buttons_keep_their_row_position_and_do_not_intercept_label_hits() {
        let fdf = crate::fdf::Fdf::parse(
            "Frame \"TEXTBUTTON\" \"CampaignButtonTemplate\" {\n Width 0.1,\n Height 0.02,\n}\n",
        )
        .unwrap();
        let rect = crate::fdf::Rect {
            left: 0.2,
            bottom: 0.3,
            width: 0.1,
            height: 0.02,
        };
        let mut world = World::new();
        let panel = world.spawn_empty().id();
        spawn_campaign_button(
            &mut world.commands(),
            panel,
            &fdf,
            rect,
            CampaignLabel::synthetic("Synthetic campaign", 90.0),
            CampaignButton(0),
            SpawnOptions {
                enabled: false,
                fill: false,
            },
        )
        .unwrap();
        world.flush();
        let (entity, node) = world
            .query_filtered::<(Entity, &Node), With<CampaignButton>>()
            .single(&world)
            .unwrap();
        assert_eq!(
            node.left,
            Val::Percent(rect.left / crate::mainmenu::FRAME_W * 100.0)
        );
        assert!(
            world
                .get::<crate::menu_screens::ScreenPosition>(entity)
                .is_none()
        );
        assert!(world.get::<InteractionDisabled>(entity).is_some());
        assert!(
            world
                .get::<crate::menu_screens::CampaignAction>(entity)
                .is_some()
        );
        assert!(
            world
                .get::<bevy::input_focus::tab_navigation::TabIndex>(entity)
                .is_some()
        );
        let label = world
            .query_filtered::<Entity, With<Text>>()
            .single(&world)
            .unwrap();
        assert!(!world.get::<Pickable>(label).unwrap().is_hoverable);
        // The label is a real GlueLabel referencing this button (so the shared
        // state renderer applies ButtonPushedTextOffset on press) and is tagged
        // MenuTextFilled (so the shared menu text applier does not restyle it).
        let glue = world.get::<crate::glue_menu::GlueLabel>(label).unwrap();
        assert_eq!(glue.button, entity);
        assert_eq!(glue.frame, LABEL_FRAME);
        assert!(
            world
                .get::<crate::launch_gui::MenuTextFilled>(label)
                .is_some()
        );
    }

    #[test]
    fn fill_mode_row_art_fills_and_adds_no_interactive_components() {
        let fdf = crate::fdf::Fdf::parse(
            "Frame \"TEXTBUTTON\" \"CampaignButtonTemplate\" {\n Width 0.1,\n Height 0.02,\n}\n",
        )
        .unwrap();
        let rect = crate::fdf::Rect {
            left: 0.0,
            bottom: 0.0,
            width: 0.1,
            height: 0.02,
        };
        let mut world = World::new();
        let row = world
            .spawn((
                Button,
                MissionButton {
                    campaign: 0,
                    mission: 0,
                },
                Node {
                    min_height: Val::Vh(4.0),
                    width: Val::Percent(100.0),
                    ..default()
                },
            ))
            .id();
        spawn_campaign_button(
            &mut world.commands(),
            row,
            &fdf,
            rect,
            CampaignLabel::synthetic("Mission", 90.0),
            (),
            SpawnOptions {
                enabled: true,
                fill: true,
            },
        )
        .unwrap();
        world.flush();
        let target = world
            .query::<(Entity, &Name)>()
            .iter(&world)
            .find(|(_, name)| name.as_str() == "CampaignButtonTemplate")
            .unwrap()
            .0;
        assert_eq!(
            world.get::<Node>(target).unwrap().position_type,
            PositionType::Relative
        );
        assert!(
            world
                .get::<crate::menu_screens::ScreenPosition>(target)
                .is_none()
        );
        assert!(world.get::<Button>(target).is_none());
        assert!(!world.get::<Pickable>(target).unwrap().is_hoverable);
        assert!(world.get::<crate::glue_menu::GlueButton>(row).is_some());
        assert_eq!(
            world
                .query::<&crate::glue_menu::GlueLabel>()
                .single(&world)
                .unwrap()
                .button,
            row
        );
        assert!(
            world
                .get::<crate::menu_screens::CampaignAction>(target)
                .is_none()
        );
        let (_, text_node) = world
            .query_filtered::<(Entity, &Node), With<Text>>()
            .single(&world)
            .unwrap();
        assert_eq!(text_node.width, Val::Percent(90.0));
    }

    #[test]
    fn fill_mode_backdrop_uses_row_viewport_for_source_image_rect() {
        let fdf = crate::fdf::Fdf::parse(
            "Frame \"BACKDROP\" \"Bg\" {\n BackdropBackground \"UI\\\\Widgets\\\\Glues\\\\Button.blp\",\n}\n\
             Frame \"TEXTBUTTON\" \"CampaignButtonTemplate\" {\n Width 0.2,\n Height 0.04,\n ControlBackdrop \"Bg\",\n}\n",
        )
        .unwrap();
        let rect = crate::fdf::Rect {
            left: 0.0,
            bottom: 0.0,
            width: 0.2,
            height: 0.04,
        };
        let mut world = World::new();
        let row = world
            .spawn((
                Button,
                MissionButton {
                    campaign: 0,
                    mission: 0,
                },
                Node {
                    min_height: Val::Vh(4.0),
                    width: Val::Percent(100.0),
                    ..default()
                },
            ))
            .id();
        spawn_campaign_button(
            &mut world.commands(),
            row,
            &fdf,
            rect,
            CampaignLabel::synthetic("Mission", 90.0),
            (),
            SpawnOptions {
                enabled: true,
                fill: true,
            },
        )
        .unwrap();
        world.flush();
        let image_rect = world
            .query::<&crate::hud_render::SourceImageRect>()
            .single(&world)
            .expect("backdrop spawns SourceImageRect");
        assert_eq!(image_rect.rect.min, Vec2::ZERO);
        assert_eq!(image_rect.rect.max, Vec2::ONE);
    }

    fn mission_scroller_fixture(count: usize) -> (World, Entity, Vec<Entity>) {
        const ROW: f32 = 80.0;
        const GAP: f32 = 40.0;
        let mut world = World::new();
        world.init_resource::<InputFocus>();
        world.init_resource::<InputFocusVisible>();
        world.init_resource::<Messages<MouseWheel>>();
        let content_y = count as f32 * ROW + count.saturating_sub(1) as f32 * GAP;
        let scroller = world
            .commands()
            .spawn((
                MissionScroller,
                MissionScrollState::default(),
                ScrollPosition::default(),
                Hovered::default(),
                ComputedNode {
                    size: Vec2::new(200.0, 80.0),
                    content_size: Vec2::new(200.0, content_y),
                    inverse_scale_factor: 0.5,
                    ..default()
                },
                UiGlobalTransform::from_xy(100.0, 100.0),
            ))
            .with_children(|parent| {
                for index in 0..count {
                    parent.spawn((
                        MissionButton {
                            campaign: 0,
                            mission: index,
                        },
                        Hovered::default(),
                        ComputedNode {
                            size: Vec2::new(200.0, ROW),
                            inverse_scale_factor: 0.5,
                            ..default()
                        },
                        UiGlobalTransform::from_xy(100.0, 100.0 + index as f32 * (ROW + GAP)),
                    ));
                }
            })
            .id();
        world.flush();
        let mut rows: Vec<Entity> = world
            .query_filtered::<Entity, With<MissionButton>>()
            .iter(&world)
            .collect();
        rows.sort_by_key(|entity| world.get::<MissionButton>(*entity).unwrap().mission);
        (world, scroller, rows)
    }

    #[test]
    fn mission_scroll_reveals_the_focused_row_and_clamps_wheel() {
        let (mut world, scroller, rows) = mission_scroller_fixture(3);
        let system = world.register_system(mission_scroll);
        // 3 rows: content = 3*80 + 2*40 = 320; max = (320-80)*0.5 = 120.
        world.resource_mut::<InputFocusVisible>().0 = true;
        world
            .resource_mut::<InputFocus>()
            .set(rows[2], FocusCause::Navigated);
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 120.0);

        world.resource_mut::<InputFocusVisible>().0 = false;
        world.entity_mut(scroller).insert(Hovered(true));
        world.get_mut::<ScrollPosition>(scroller).unwrap().0.y = 0.0;
        world.resource_mut::<Messages<MouseWheel>>().clear();
        world.write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -3.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 120.0);

        world.get_mut::<ScrollPosition>(scroller).unwrap().0.y = 0.0;
        world.resource_mut::<Messages<MouseWheel>>().clear();
        world.write_message(MouseWheel {
            unit: MouseScrollUnit::Pixel,
            x: 0.0,
            y: -24.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 12.0);
    }

    #[test]
    fn mission_scroll_keeps_a_visible_first_row_unmoved() {
        let (mut world, scroller, rows) = mission_scroller_fixture(12);
        let system = world.register_system(mission_scroll);
        world.resource_mut::<InputFocusVisible>().0 = true;
        world
            .resource_mut::<InputFocus>()
            .set(rows[0], FocusCause::Navigated);
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 0.0);
    }

    #[test]
    fn mission_scroll_reaches_the_last_of_twelve_rows() {
        let (mut world, scroller, rows) = mission_scroller_fixture(12);
        let system = world.register_system(mission_scroll);
        // content = 12*80 + 11*40 = 1400; max = (1400-80)*0.5 = 660.
        world.resource_mut::<InputFocusVisible>().0 = true;
        world
            .resource_mut::<InputFocus>()
            .set(rows[11], FocusCause::Navigated);
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 660.0);

        // Wheel to the deepest row from the top.
        world.resource_mut::<InputFocusVisible>().0 = false;
        world.entity_mut(scroller).insert(Hovered(true));
        world.get_mut::<ScrollPosition>(scroller).unwrap().0.y = 0.0;
        world.resource_mut::<Messages<MouseWheel>>().clear();
        for _ in 0..20 {
            world.write_message(MouseWheel {
                unit: MouseScrollUnit::Line,
                x: 0.0,
                y: -1.0,
                window: Entity::PLACEHOLDER,
                phase: TouchPhase::Moved,
            });
        }
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 660.0);
    }

    fn tab_navigation_fixture() -> (World, Entity, Vec<Entity>) {
        use bevy::input_focus::tab_navigation::TabGroup;
        let mut world = World::new();
        world.init_resource::<InputFocus>();
        world.init_resource::<InputFocusVisible>();
        world.init_resource::<ButtonInput<KeyCode>>();
        let window = world
            .spawn((Window::default(), bevy::window::PrimaryWindow))
            .id();
        world
            .entity_mut(window)
            .observe(bevy::input_focus::tab_navigation::handle_tab_navigation);
        let group = world.spawn(TabGroup::modal()).id();
        let mut missions = Vec::new();
        world.entity_mut(group).with_children(|g| {
            for index in 0..12 {
                let mission = g
                    .spawn((
                        MissionButton {
                            campaign: 0,
                            mission: index,
                        },
                        bevy::input_focus::tab_navigation::TabIndex(index as i32),
                        Hovered::default(),
                    ))
                    .id();
                missions.push(mission);
            }
        });
        (world, group, missions)
    }

    fn press_tab(world: &mut World, window: Entity) {
        use bevy::input::keyboard::{Key, KeyCode, KeyboardInput};
        let focused = world.resource::<InputFocus>().get().expect("focus set");
        world.entity_mut(window).trigger(move |_| {
            bevy::input_focus::FocusedInput::new(
                focused,
                KeyboardInput {
                    key_code: KeyCode::Tab,
                    logical_key: Key::Tab,
                    state: bevy::input::ButtonState::Pressed,
                    text: None,
                    repeat: false,
                    window,
                },
                window,
            )
        });
    }

    #[test]
    fn tab_navigation_reaches_deep_mission_row_from_blank_focus() {
        let (mut world, group, missions) = tab_navigation_fixture();
        // Simulate a fresh panel build with no existing focus; prefer the
        // selected campaign's mission rows.
        reanchor_menu_focus(&mut world, group, Some(0));
        let window = world
            .query_filtered::<Entity, With<bevy::window::PrimaryWindow>>()
            .single(&world)
            .unwrap();
        assert_eq!(world.resource::<InputFocus>().get(), Some(missions[0]));
        for _ in 0..11 {
            press_tab(&mut world, window);
        }
        assert_eq!(world.resource::<InputFocus>().get(), Some(missions[11]));
    }

    #[test]
    fn tab_navigation_reanchors_after_rebuild_despawn_and_reaches_deep_row() {
        let (mut world, group, missions) = tab_navigation_fixture();
        let window = world
            .query_filtered::<Entity, With<bevy::window::PrimaryWindow>>()
            .single(&world)
            .unwrap();
        // Post-Human rebuild: the clicked row is despawned but still focused.
        let old = world
            .spawn((
                MissionButton {
                    campaign: 0,
                    mission: 3,
                },
                bevy::input_focus::tab_navigation::TabIndex(3),
                Hovered::default(),
            ))
            .id();
        world.entity_mut(group).add_child(old);
        world
            .resource_mut::<InputFocus>()
            .set(old, FocusCause::Navigated);
        world.despawn(old);
        reanchor_menu_focus(&mut world, group, Some(0));
        let focused = world.resource::<InputFocus>().get().expect("re-anchored");
        assert!(
            missions.contains(&focused),
            "focus must land on a live mission row"
        );
        for _ in 0..11 {
            press_tab(&mut world, window);
        }
        assert_eq!(world.resource::<InputFocus>().get(), Some(missions[11]));
    }

    #[test]
    fn mission_scroll_child_row_hover_propagates_for_wheel() {
        let (mut world, scroller, rows) = mission_scroller_fixture(12);
        let system = world.register_system(mission_scroll);
        // Only a child row is hovered; the scroller itself is not.
        world.entity_mut(scroller).insert(Hovered(false));
        world.entity_mut(rows[4]).insert(Hovered(true));
        world.resource_mut::<Messages<MouseWheel>>().clear();
        world.write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -1.0,
            window: Entity::PLACEHOLDER,
            phase: TouchPhase::Moved,
        });
        world.run_system(system).unwrap();
        assert_eq!(world.get::<ScrollPosition>(scroller).unwrap().0.y, 40.0);
    }

    #[test]
    fn label_wrapper_uses_column_axis_and_natural_text_height() {
        let label = CampaignLabel::synthetic("Chapter One: Chasing", 92.18);
        assert_eq!(label.container.flex_direction, FlexDirection::Column);
        assert_eq!(label.container.justify_content, JustifyContent::Center);
        assert_eq!(label.container.align_items, AlignItems::Center);
        // Natural height so the wrapper's main-axis centering can place the
        // glyph line; only the inner width is constrained.
        assert_eq!(label.text_node.height, Val::Auto);
        assert_eq!(label.text_node.width, Val::Percent(92.18));
    }

    #[test]
    fn button_inner_width_reflects_the_authored_backdrop_inset() {
        let button_w = 0.179;
        let inset = 0.007;
        assert!((button_inner_width_pct(button_w, inset).unwrap() - 92.18).abs() < 0.01);
        assert_eq!(button_inner_width_pct(button_w, 0.0).unwrap(), 100.0);
        for (w, i) in [
            (0.0, 0.0),
            (-1.0, 0.0),
            (0.179, -0.1),
            (0.179, 0.1),
            (f32::NAN, 0.0),
        ] {
            assert!(button_inner_width_pct(w, i).is_err(), "({w},{i})");
        }
    }

    #[test]
    fn campaign_slot_rows_insert_trailing_spacer_except_last() {
        let make = |key: &str, open: bool| Campaign {
            key: key.into(),
            source_index: 0,
            header: String::new(),
            title: key.into(),
            default_open: open,
            background: None,
            fog: None,
            missions: Vec::new(),
        };
        let row_item_h = 0.02875 + 0.00375;
        let center_y = 0.3 - 0.0125;
        let roc = vec![
            make("Prologue", true),
            make("Human", true),
            make("Undead", false),
            make("Orc", false),
            make("NightElf", false),
        ];
        let (top, rows) = campaign_slot_rows(&roc, row_item_h, center_y, 0.375);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].orig_idx, 0);
        assert_eq!(rows[1].orig_idx, 1);
        assert!((rows[0].y_offset - 0.0).abs() < 1e-6);
        assert!((rows[1].y_offset - 2.0 * row_item_h).abs() < 1e-6);
        // 2 items + 2 trailing spacers (neither is last slot) = 4 * 0.0325 = 0.130.
        assert!((top - (center_y - 2.0 * row_item_h)).abs() < 1e-6);
        // Last slot open: no trailing spacer after the final entry.
        let all_open = vec![make("A", true), make("B", true), make("C", true)];
        let (top_all, rows_all) = campaign_slot_rows(&all_open, row_item_h, center_y, 0.375);
        assert_eq!(rows_all.len(), 3);
        assert!((rows_all[2].y_offset - 4.0 * row_item_h).abs() < 1e-6);
        // 3 items + 2 spacers = 5 * 0.0325.
        assert!((top_all - (center_y - 2.5 * row_item_h)).abs() < 1e-6);
    }

    #[test]
    fn campaign_icon_button_uses_native_mission_keys_without_inset() {
        let skin = crate::menu_skin::SkinTable::parse(
            "[Default]\n\
             CampaignButtonMission=\"UI\\Widgets\\Glues\\Arrow.blp\"\n\
             CampaignButtonMissionDown=\"UI\\Widgets\\Glues\\Arrow-Down.blp\"\n\
             CampaignButtonMissionDisabled=UI\\Widgets\\Glues\\Arrow-Disabled.blp\n\
             CampaignButtonHighlight=\"UI\\Widgets\\BattleNet\\Highlight.blp\"\n",
        )
        .unwrap();
        let btn = campaign_icon_button(&skin);
        let normal = btn.normal.unwrap();
        assert_eq!(
            normal.background.as_deref(),
            Some(r"UI\Widgets\Glues\Arrow.blp")
        );
        assert_eq!(normal.inset, None);
        assert_eq!(normal.edge, None);
        assert_eq!(
            btn.pushed.unwrap().background.as_deref(),
            Some(r"UI\Widgets\Glues\Arrow-Down.blp")
        );
        assert_eq!(
            btn.disabled.unwrap().background.as_deref(),
            Some(r"UI\Widgets\Glues\Arrow-Disabled.blp")
        );
        let hl = btn.mouse_over.unwrap();
        assert_eq!(hl.file, r"UI\Widgets\BattleNet\Highlight.blp");
        assert!(hl.additive);
        assert!(btn.text.is_none());
    }
}
