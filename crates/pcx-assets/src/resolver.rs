use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::Mutex,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    ArchiveLayer, AssetPath, GameMode, LayerKind, OverrideDirectory, PathError, SourceContent,
    SourceError, SourceInfo,
};

/// Per-asset decoded ceiling for [`Resolver::index`]/[`Resolver::write_index`].
///
/// Matches the MPQ unbounded-extraction ceiling (`pcx_mpq` 64 MiB): an
/// inventoried override file larger than this is refused before allocation
/// instead of being read whole to validate provenance that is then dropped.
pub const MAX_INDEX_ASSET_BYTES: u64 = 64 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("preload cache: {0}")]
    PreloadCache(&'static str),
    #[error(transparent)]
    Path(#[from] PathError),
    #[error("layer {layer:?} has an invalid path: {source}")]
    LayerPath {
        layer: String,
        #[source]
        source: PathError,
    },
    #[error("unknown layer kind {kind:?}")]
    UnknownLayerKind { kind: String },
    #[error("unknown layer {layer:?}")]
    UnknownLayer { layer: String },
    #[error("missing layer {layer:?} at {location:?}")]
    MissingLayer {
        layer: String,
        location: Option<PathBuf>,
    },
    #[error("no asset layers were supplied")]
    NoLayers,
    #[error("layer {layer:?} has missing or empty {field} provenance")]
    InvalidIdentity { layer: String, field: &'static str },
    #[error("archive layer {layer:?} must be MPQ or CASC, not an override")]
    InvalidArchiveKind { layer: String },
    #[error("layer id {layer:?} is ambiguous")]
    AmbiguousLayer { layer: String },
    #[error("archive priority {priority} is ambiguous between {layers:?}")]
    AmbiguousPriority { priority: u32, layers: [String; 2] },
    #[error("path {path} is ambiguous in layer {layer:?}: {candidates:?}")]
    AmbiguousPath {
        layer: String,
        path: AssetPath,
        candidates: Vec<String>,
    },
    #[error("override root {location:?} is not a directory")]
    InvalidOverrideRoot { location: PathBuf },
    #[error("path {location:?} cannot be represented losslessly as UTF-8")]
    PathEncoding { location: PathBuf },
    #[error("layer {layer:?} contains an unsafe/non-regular entry at {location:?}")]
    UnsafeEntry { layer: String, location: PathBuf },
    #[error("override path {location:?} aliases reserved index.json metadata")]
    ReservedPath { location: PathBuf },
    #[error("asset {path} is absent from every mounted layer")]
    MissingAsset { path: AssetPath },
    #[error("layer {layer:?} listed {path} but returned no content")]
    MissingContent { layer: String, path: AssetPath },
    #[error("layer {layer:?}, path {path:?}: {source}")]
    Source {
        layer: String,
        path: Option<AssetPath>,
        #[source]
        source: SourceError,
    },
    #[error(
        "layer {layer:?}, asset {path} is truncated: expected {expected}, received {actual} bytes"
    )]
    TruncatedInput {
        layer: String,
        path: AssetPath,
        expected: u64,
        actual: u64,
    },
    #[error(
        "layer {layer:?}, asset {path} has excess bytes: expected {expected}, received {actual}"
    )]
    LengthMismatch {
        layer: String,
        path: AssetPath,
        expected: u64,
        actual: u64,
    },
    #[error("layer {layer:?}, asset {path}: cannot allocate {length} bytes")]
    Allocation {
        layer: String,
        path: AssetPath,
        length: u64,
    },
    #[error("layer {layer:?}, location {location:?}: {source}")]
    Io {
        layer: String,
        location: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot encode asset index: {0}")]
    IndexJson(#[from] serde_json::Error),
}

/// The winning layer and exact locator supplied by it, not a guessed edition.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Provenance {
    pub source: SourceInfo,
    /// None for the overriding filesystem layer; otherwise caller-supplied.
    pub archive_priority: Option<u32>,
    pub locator: String,
    pub byte_length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAsset {
    pub path: AssetPath,
    pub bytes: Vec<u8>,
    pub provenance: Provenance,
}

/// Project-owned metadata format. This contains provenance, never asset bytes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AssetIndex {
    pub schema_version: u32,
    pub mode: String,
    /// Winning provenance for every path in the mounted inventories.
    pub assets: BTreeMap<AssetPath, Provenance>,
}

impl AssetIndex {
    pub fn to_json(&self) -> Result<String, Error> {
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        Ok(json)
    }

    /// Reads back a generated `override/index.json`. The schema version
    /// must be the one this build writes; anything else is refused rather
    /// than reinterpreted.
    pub fn from_json(text: &str) -> Result<Self, Error> {
        let index: AssetIndex = serde_json::from_str(text)?;
        if index.schema_version != 1 {
            return Err(Error::InvalidIdentity {
                layer: "override/index.json".into(),
                field: "schema_version",
            });
        }
        Ok(index)
    }
}

struct MountedArchive {
    priority: u32,
    info: SourceInfo,
    source: Box<dyn crate::ContentSource>,
    members: BTreeMap<AssetPath, String>,
}

/// Resolution is override first, then caller-defined descending archive priority.
/// Mode is recorded, never used to invent an archive or gameplay-data policy.
pub struct Resolver {
    mode: GameMode,
    overrides: Option<OverrideDirectory>,
    archives: Vec<MountedArchive>,
    paths: BTreeSet<AssetPath>,
    preloaded: Mutex<PreloadCache>,
}

struct PreloadCache {
    entries: BTreeMap<AssetPath, ResolvedAsset>,
    bytes: usize,
}

impl Resolver {
    pub fn new(
        mode: GameMode,
        overrides: Option<OverrideDirectory>,
        mut archives: Vec<ArchiveLayer>,
    ) -> Result<Self, Error> {
        if overrides.is_none() && archives.is_empty() {
            return Err(Error::NoLayers);
        }
        let mut identities = BTreeSet::new();
        if let Some(overrides) = &overrides {
            identities.insert(overrides.info.id.clone());
        }
        let mut priorities = BTreeMap::new();
        for archive in &archives {
            let info = archive.source.info();
            info.validate()?;
            if info.kind == LayerKind::Override {
                return Err(Error::InvalidArchiveKind {
                    layer: info.id.clone(),
                });
            }
            if !identities.insert(info.id.clone()) {
                return Err(Error::AmbiguousLayer {
                    layer: info.id.clone(),
                });
            }
            if let Some(previous) = priorities.insert(archive.priority, info.id.clone()) {
                return Err(Error::AmbiguousPriority {
                    priority: archive.priority,
                    layers: [previous, info.id.clone()],
                });
            }
        }
        archives.sort_by_key(|archive| std::cmp::Reverse(archive.priority));
        let mut mounted = Vec::new();
        let mut paths = BTreeSet::new();
        if let Some(overrides) = &overrides {
            paths.extend(overrides.paths().cloned());
        }
        for archive in archives {
            let info = archive.source.info().clone();
            let mut members = BTreeMap::new();
            let originals = archive.source.paths().map_err(|source| Error::Source {
                layer: info.id.clone(),
                path: None,
                source,
            })?;
            for member in originals {
                let path = AssetPath::new(&member).map_err(|source| Error::LayerPath {
                    layer: info.id.clone(),
                    source,
                })?;
                if let Some(previous) = members.insert(path.clone(), member.clone()) {
                    return Err(Error::AmbiguousPath {
                        layer: info.id.clone(),
                        path,
                        candidates: vec![previous, member],
                    });
                }
            }
            paths.extend(members.keys().cloned());
            mounted.push(MountedArchive {
                priority: archive.priority,
                info,
                source: archive.source,
                members,
            });
        }
        Ok(Self {
            mode,
            overrides,
            archives: mounted,
            paths,
            preloaded: Mutex::new(PreloadCache {
                entries: BTreeMap::new(),
                bytes: 0,
            }),
        })
    }

    pub fn mode(&self) -> GameMode {
        self.mode
    }

    pub fn paths(&self) -> impl Iterator<Item = &AssetPath> {
        self.paths.iter()
    }

    /// The first inventoried source for a path, without reading its contents.
    /// Resolution must still validate the source's read and declared length.
    pub fn source_for(&self, value: &str) -> Result<&SourceInfo, Error> {
        let path = AssetPath::new(value)?;
        if let Some(overrides) = &self.overrides
            && overrides.contains(&path)
        {
            return Ok(&overrides.info);
        }
        self.archives
            .iter()
            .find(|archive| archive.members.contains_key(&path))
            .map(|archive| &archive.info)
            .ok_or(Error::MissingAsset { path })
    }

    pub fn layer_info(&self, id: &str) -> Result<&SourceInfo, Error> {
        if let Some(overrides) = &self.overrides
            && overrides.info.id == id
        {
            return Ok(&overrides.info);
        }
        self.archives
            .iter()
            .find(|archive| archive.info.id == id)
            .map(|archive| &archive.info)
            .ok_or_else(|| Error::UnknownLayer { layer: id.into() })
    }

    pub fn resolve(&self, value: &str) -> Result<ResolvedAsset, Error> {
        self.resolve_with_budget(value, None)
    }
    /// Resolve the winning source with a decoded-payload byte limit.
    ///
    /// Check cached bytes before cloning. For uncached data, the winning source
    /// must enforce the decoded limit before allocation. Return its error if
    /// it cannot do so.
    pub fn resolve_bounded(&self, value: &str, limit: u64) -> Result<ResolvedAsset, Error> {
        self.resolve_with_budget(value, Some(limit))
    }
    /// Return the decoded byte count and retain archive winners for later reads.
    ///
    /// Overrides are read on demand at their mounted length. Cached archive
    /// winners must fit each subsequent bounded read before being cloned.
    /// A new archive entry is refused if it would exceed the shared cache limit
    /// of 4,096 entries or 128 MiB of decoded bytes.
    pub fn preload_bounded(&self, value: &str, limit: u64) -> Result<usize, Error> {
        // Fast path: a retained winner already satisfies the limit, so no
        // re-extraction is needed to learn its length.
        if let Ok(asset_path) = AssetPath::new(value)
            && let Ok(cache) = self.preloaded.lock()
            && let Some(asset) = cache.entries.get(&asset_path)
            && (asset.provenance.byte_length <= limit)
        {
            return Ok(asset.bytes.len());
        }
        let asset = self.resolve_bounded(value, limit)?;
        let bytes = asset.bytes.len();
        if asset.provenance.archive_priority.is_none() {
            return Ok(bytes);
        }
        let mut cache = self
            .preloaded
            .lock()
            .map_err(|_| Error::PreloadCache("poisoned"))?;
        if !cache.entries.contains_key(&asset.path) {
            // Application memory ceilings, unrelated to authored preload timeouts.
            if cache.entries.len() >= 4096
                || cache.bytes.checked_add(bytes).is_none_or(|n| n > 128 << 20)
            {
                return Err(Error::PreloadCache(
                    "asset count or retained byte budget exceeded",
                ));
            }
            cache.bytes += bytes;
            cache.entries.insert(asset.path.clone(), asset);
        }
        Ok(bytes)
    }
    /// Retained archive asset count and bytes, for loading diagnostics.
    pub fn preload_cache_usage(&self) -> Result<(usize, usize), Error> {
        let cache = self
            .preloaded
            .lock()
            .map_err(|_| Error::PreloadCache("poisoned"))?;
        Ok((cache.entries.len(), cache.bytes))
    }
    /// Release retained archive winners and return their prior count and byte total.
    pub fn release_preloaded(&self) -> Result<(usize, usize), Error> {
        let mut cache = self
            .preloaded
            .lock()
            .map_err(|_| Error::PreloadCache("poisoned"))?;
        let usage = (cache.entries.len(), cache.bytes);
        cache.entries.clear();
        cache.bytes = 0;
        Ok(usage)
    }
    #[cfg_attr(
        feature = "profile-cpu",
        tracing::instrument(skip_all, target = "pcx_cpu", name = "assets.resolve")
    )]
    fn resolve_with_budget(&self, value: &str, limit: Option<u64>) -> Result<ResolvedAsset, Error> {
        let path = AssetPath::new(value)?;
        if let Some(overrides) = &self.overrides
            && overrides.contains(&path)
        {
            let content = match limit {
                Some(limit) => overrides.read_bounded(&path, limit)?,
                None => overrides.read(&path)?,
            };
            return resolved(path, content, &overrides.info, None, limit);
        }
        if let Some(asset) = self
            .preloaded
            .lock()
            .map_err(|_| Error::PreloadCache("poisoned"))?
            .entries
            .get(&path)
        {
            if let Some(limit) = limit
                && asset.provenance.byte_length > limit
            {
                return Err(Error::Source {
                    layer: asset.provenance.source.id.clone(),
                    path: Some(path),
                    source: SourceError::Limit {
                        requested: asset.provenance.byte_length,
                        limit,
                    },
                });
            }
            return Ok(asset.clone());
        }
        for archive in &self.archives {
            if let Some(member) = archive.members.get(&path) {
                let content = match limit {
                    Some(limit) => archive.source.read_bounded(member, limit),
                    None => archive.source.read(member),
                }
                .map_err(|source| Error::Source {
                    layer: archive.info.id.clone(),
                    path: Some(path.clone()),
                    source,
                })?
                .ok_or_else(|| Error::MissingContent {
                    layer: archive.info.id.clone(),
                    path: path.clone(),
                })?;
                return resolved(path, content, &archive.info, Some(archive.priority), limit);
            }
        }
        Err(Error::MissingAsset { path })
    }

    /// Resolve and validate every inventoried path. Any failed winner aborts;
    /// an error is never hidden by falling back to a lower layer.
    pub fn index(&self) -> Result<AssetIndex, Error> {
        self.index_bounded(MAX_INDEX_ASSET_BYTES)
    }

    /// Bounded variant of [`Self::index`]: each inventoried asset is refused
    /// before allocation when its decoded length exceeds `limit`.
    pub fn index_bounded(&self, limit: u64) -> Result<AssetIndex, Error> {
        let mut assets = BTreeMap::new();
        for path in &self.paths {
            let asset = self.resolve_bounded(path.as_str(), limit)?;
            assets.insert(path.clone(), asset.provenance);
        }
        Ok(AssetIndex {
            schema_version: 1,
            mode: self.mode.to_string(),
            assets,
        })
    }

    /// Write `index.json` in the mounted override directory.
    ///
    /// Resolve every path, then write and sync a temporary file before
    /// replacing the previous index.
    pub fn write_index(&self) -> Result<PathBuf, Error> {
        self.write_index_bounded(MAX_INDEX_ASSET_BYTES)
    }

    /// Bounded variant of [`Self::write_index`].
    pub fn write_index_bounded(&self, limit: u64) -> Result<PathBuf, Error> {
        let overrides = self.overrides.as_ref().ok_or_else(|| Error::MissingLayer {
            layer: "override directory".into(),
            location: None,
        })?;
        overrides.check_root()?;
        let json = self.index_bounded(limit)?.to_json()?;
        let destination = overrides.root.join("index.json");
        match fs::symlink_metadata(&destination) {
            Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
                return Err(Error::UnsafeEntry {
                    layer: overrides.info.id.clone(),
                    location: destination,
                });
            }
            Ok(_) => {}
            Err(source) if source.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(Error::Io {
                    layer: overrides.info.id.clone(),
                    location: destination,
                    source,
                });
            }
        }
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        let temporary_path = overrides.root.join(format!(
            ".pcx-assets-index-{}-{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let io_error = |location: &PathBuf, source| Error::Io {
            layer: overrides.info.id.clone(),
            location: location.clone(),
            source,
        };
        let temporary = {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)
                .map_err(|source| io_error(&temporary_path, source))?;
            let temporary = TempIndex(temporary_path);
            file.write_all(json.as_bytes())
                .map_err(|source| io_error(&temporary.0, source))?;
            file.sync_all()
                .map_err(|source| io_error(&temporary.0, source))?;
            temporary
        };
        fs::rename(&temporary.0, &destination).map_err(|source| io_error(&destination, source))?;
        // File sync alone does not make the rename durable; sync the
        // override directory so the published index survives power loss.
        #[cfg(unix)]
        fs::File::open(&overrides.root)
            .and_then(|dir| dir.sync_all())
            .map_err(|source| io_error(&overrides.root, source))?;
        Ok(destination)
    }
}

struct TempIndex(PathBuf);
impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn resolved(
    path: AssetPath,
    content: SourceContent,
    info: &SourceInfo,
    archive_priority: Option<u32>,
    limit: Option<u64>,
) -> Result<ResolvedAsset, Error> {
    check_length(
        &info.id,
        &path,
        content.declared_length,
        content.bytes.len() as u64,
    )?;
    if let Some(limit) = limit
        && content.declared_length > limit
    {
        return Err(Error::Source {
            layer: info.id.clone(),
            path: Some(path),
            source: SourceError::Limit {
                requested: content.declared_length,
                limit,
            },
        });
    }
    if content.locator.trim().is_empty() {
        return Err(Error::InvalidIdentity {
            layer: info.id.clone(),
            field: "content locator",
        });
    }
    Ok(ResolvedAsset {
        path,
        bytes: content.bytes,
        provenance: Provenance {
            source: info.clone(),
            archive_priority,
            locator: content.locator,
            byte_length: content.declared_length,
        },
    })
}

pub(crate) fn check_length(
    layer: &str,
    path: &AssetPath,
    expected: u64,
    actual: u64,
) -> Result<(), Error> {
    if actual < expected {
        Err(Error::TruncatedInput {
            layer: layer.into(),
            path: path.clone(),
            expected,
            actual,
        })
    } else if actual > expected {
        Err(Error::LengthMismatch {
            layer: layer.into(),
            path: path.clone(),
            expected,
            actual,
        })
    } else {
        Ok(())
    }
}
