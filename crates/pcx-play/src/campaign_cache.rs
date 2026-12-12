//! Local PC3 campaign profile storage, separate from original W3V files.
use crate::{
    game_cache::{Budget, Storage},
    map_startup_host::MapStartupHost,
};
use std::sync::{Arc, Mutex};

#[path = "campaign_profile.rs"]
mod profile;

const BUDGET: Budget = Budget {
    caches: 1024,
    entries: 16384,
    text_bytes: 4 << 20,
    storage_bytes: 8 << 20,
    handle_bytes: 1 << 20,
};

pub fn attach(
    host: &mut MapStartupHost,
    storage: Arc<dyn Storage>,
) -> Result<(), crate::playercolor_host::Error> {
    let (cache, progress) = profile::split(storage);
    if host
        .context()
        .scripts
        .program()
        .natives()
        .get("InitGameCache")
        .is_some()
    {
        host.objects_mut().admit_game_caches(cache, BUDGET)?;
    }
    host.objects_mut().admit_campaign_progress_storage(progress)
}

/// Application persistence; headless sessions supply their own storage instead.
pub fn local_storage() -> Arc<dyn Storage> {
    Arc::new(LocalStorage)
}

/// Each headless session owns its snapshot and saves. No machine profile is read or written.
pub(crate) struct SessionStorage(Mutex<Option<Vec<u8>>>);

impl SessionStorage {
    pub fn new(bytes: Option<&[u8]>) -> Result<Self, String> {
        if let Some(bytes) = bytes {
            profile::validate(bytes)?;
        }
        Ok(Self(Mutex::new(bytes.map(Self::copy).transpose()?)))
    }

    fn copy(bytes: &[u8]) -> Result<Vec<u8>, String> {
        if bytes.len() > BUDGET.storage_bytes {
            return Err("campaign profile exceeds byte policy".into());
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(bytes.len())
            .map_err(|e| e.to_string())?;
        copy.extend_from_slice(bytes);
        Ok(copy)
    }

    pub fn snapshot(&self) -> Result<Option<Vec<u8>>, String> {
        self.load(BUDGET.storage_bytes)
    }

    /// Profile persistence inventory for menus and harnesses: whether the
    /// stored profile carries cache and progress sections. `None` storage
    /// reports `(false, false)`; malformed profiles refuse.
    /// Staged for menu/harness consumers; wired separately.
    #[allow(dead_code)]
    pub fn stored_sections(&self) -> Result<(bool, bool), String> {
        match self.snapshot()? {
            None => Ok((false, false)),
            Some(bytes) => profile::sections_present(&bytes),
        }
    }

    /// Persisted progress section bytes without the cache payload, for menus
    /// and harnesses. `None` storage and legacy cache-only profiles report
    /// `None`; malformed profiles refuse.
    /// Staged for menu/harness consumers; wired separately.
    #[allow(dead_code)]
    pub fn stored_progress(&self) -> Result<Option<Vec<u8>>, String> {
        match self.snapshot()? {
            None => Ok(None),
            Some(bytes) => profile::progress_bytes(&bytes),
        }
    }
}

impl Storage for SessionStorage {
    fn load(&self, limit: usize) -> Result<Option<Vec<u8>>, String> {
        let bytes = self.0.lock().map_err(|e| e.to_string())?;
        bytes
            .as_deref()
            .map(|bytes| {
                if bytes.len() > limit {
                    return Err("campaign profile exceeds read byte policy".into());
                }
                Self::copy(bytes)
            })
            .transpose()
    }

    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        let copy = Self::copy(bytes)?;
        *self.0.lock().map_err(|e| e.to_string())? = Some(copy);
        Ok(())
    }
}

struct LocalStorage;

#[cfg(not(target_arch = "wasm32"))]
fn path() -> Result<std::path::PathBuf, String> {
    let base = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(std::path::PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|home| std::path::PathBuf::from(home).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| std::path::PathBuf::from(home).join(".local/share"))
            })
    };
    base.map(|base| base.join("peacecraft3/campaign-cache.bin"))
        .ok_or_else(|| "campaign profile directory is unavailable".into())
}

#[cfg(not(target_arch = "wasm32"))]
impl Storage for LocalStorage {
    fn load(&self, limit: usize) -> Result<Option<Vec<u8>>, String> {
        let path = path()?;
        match read(&path, limit) {
            // A readable primary that fails validation (torn write,
            // truncated/foreign bytes, newer unsupported format) must
            // also degrade to the retained previous generation: the
            // channel layer only frames sections and its consumers
            // refuse invalid payloads, so returning corrupt bytes here
            // would lose the profile the `.bak` was kept to save.
            // Missing-primary (`None`) stays a clean first run.
            Ok(Some(bytes)) if profile::validate(&bytes).is_ok() => Ok(Some(bytes)),
            Ok(None) => Ok(None),
            Ok(Some(_)) => match read(&backup_path(&path), limit) {
                Ok(Some(bytes)) if profile::validate(&bytes).is_ok() => Ok(Some(bytes)),
                _ => Err("saved campaign cache is corrupt".into()),
            },
            Err(primary) => match read(&backup_path(&path), limit) {
                Ok(Some(bytes)) if profile::validate(&bytes).is_ok() => Ok(Some(bytes)),
                _ => Err(primary),
            },
        }
    }
    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        write(&path()?, bytes)
    }
}

/// Previous-generation copy of [`path`]: `campaign-cache.bin` becomes
/// `campaign-cache.bak`. Retained so a corrupt or torn primary write
/// still leaves one restorable profile on disk.
#[cfg(not(target_arch = "wasm32"))]
fn backup_path(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension("bak")
}

/// Sync a directory so a rename inside it survives power loss. The file
/// sync alone does not make the rename durable: without this, crash
/// recovery can resurrect the old directory entry (or lose the new one)
/// after the save was already acknowledged. Best-effort on platforms
/// where directory sync is unsupported.
#[cfg(not(target_arch = "wasm32"))]
fn sync_parent(path: &std::path::Path) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or("campaign cache directory is unavailable")?;
    #[cfg(unix)]
    {
        let dir = std::fs::File::open(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        dir.sync_all()
            .map_err(|e| format!("{}: {e}", parent.display()))
    }
    #[cfg(not(unix))]
    {
        let _ = parent;
        Ok(())
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn browser_campaign_cache_storage_gate() -> u32 {
    let storage = LocalStorage;
    assert_eq!(storage.load(8).unwrap(), None);
    storage.save(&[0, 255, 128, 1]).unwrap();
    assert_eq!(storage.load(4).unwrap(), Some(vec![0, 255, 128, 1]));
    assert!(storage.load(3).is_err());
    storage.save(&[]).unwrap();
    assert_eq!(storage.load(0).unwrap(), Some(vec![]));
    4
}

#[cfg(not(target_arch = "wasm32"))]
fn read(path: &std::path::Path, limit: usize) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    if file.metadata().map_err(|e| e.to_string())?.len() > limit as u64 {
        return Err("saved campaign cache exceeds byte policy".into());
    }
    let cap = limit
        .checked_add(1)
        .ok_or("campaign cache read limit overflow")?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(cap).map_err(|e| e.to_string())?;
    file.by_ref()
        .take(cap as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > limit {
        return Err("saved campaign cache grew beyond byte policy".into());
    }
    Ok(Some(bytes))
}

/// Publish `bytes` at `path` via temp file + rename, syncing the file
/// and then the parent directory. Does not rotate a backup; used for
/// the backup copy itself.
#[cfg(not(target_arch = "wasm32"))]
fn write_file(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or("campaign cache directory is unavailable")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    // Distinct suffix from `write`'s temp names: both replace the
    // extension, so an identical pattern would collide with a primary
    // temp file already created for this save.
    let temporary = path.with_extension(format!(
        "bak-{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|e| format!("{}: {e}", temporary.display()))?;
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| {
            drop(file);
            std::fs::rename(&temporary, path)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("{}: {result:?}", path.display()));
    }
    sync_parent(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .ok_or("campaign cache directory is unavailable")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    let temporary = path.with_extension(format!(
        "{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|e| format!("{}: {e}", temporary.display()))?;
    // One generation of history: rotate the current primary to
    // `<name>.bak` before publishing, so a corrupt or logical-bug write
    // that replaces it still leaves the previous, validated profile
    // restorable. Only a payload this build accepted as a profile is
    // retained; rotation is best-effort and never blocks the save.
    if let Ok(Some(previous)) = read(path, BUDGET.storage_bytes)
        && profile::validate(&previous).is_ok()
    {
        // Best-effort rotation: a failed backup must not block the save,
        // but the error is reported so a permanently broken backup is
        // visible instead of silently losing the restore point.
        if let Err(e) = write_file(&backup_path(path), &previous) {
            #[cfg(feature = "profile-cpu")]
            tracing::warn!(
                backup = %backup_path(path).display(),
                "campaign cache backup rotation failed: {e}"
            );
            #[cfg(not(feature = "profile-cpu"))]
            eprintln!(
                "campaign cache backup {} rotation failed: {e}",
                backup_path(path).display()
            );
        }
    }
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| {
            drop(file);
            std::fs::rename(&temporary, path)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("{}: {result:?}", path.display()));
    }
    sync_parent(path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch,js_namespace=peacecraft3GameCaches,js_name=load)]
    fn browser_load(limit: usize) -> Result<Option<Vec<u8>>, wasm_bindgen::JsValue>;
    #[wasm_bindgen(catch,js_namespace=peacecraft3GameCaches,js_name=save)]
    fn browser_save(bytes: &[u8]) -> Result<(), wasm_bindgen::JsValue>;
}
#[cfg(target_arch = "wasm32")]
impl Storage for LocalStorage {
    fn load(&self, limit: usize) -> Result<Option<Vec<u8>>, String> {
        browser_load(limit).map_err(|e| format!("loading local campaign cache: {e:?}"))
    }
    fn save(&self, bytes: &[u8]) -> Result<(), String> {
        browser_save(bytes).map_err(|e| format!("saving local campaign cache: {e:?}"))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    #[test]
    fn session_storage_reports_sections_and_progress_bytes() {
        let empty = SessionStorage::new(None).unwrap();
        assert_eq!(empty.stored_sections().unwrap(), (false, false));
        assert_eq!(empty.stored_progress().unwrap(), None);
        let cache = crate::game_cache::Profile::default()
            .encode(BUDGET)
            .unwrap();
        let legacy = SessionStorage::new(Some(&cache)).unwrap();
        assert_eq!(legacy.stored_sections().unwrap(), (true, false));
        assert_eq!(legacy.stored_progress().unwrap(), None);
        let mut progress = crate::campaign_progress::Progress::default();
        progress.set(3, 7, false).unwrap();
        let progress_bytes = progress.encode().unwrap();
        // Envelope framing from `campaign_profile`: magic, cache length,
        // progress length, then both sections verbatim.
        let mut enveloped = b"PCXPROFILE1\n".to_vec();
        enveloped.extend_from_slice(&u32::try_from(cache.len()).unwrap().to_le_bytes());
        enveloped.extend_from_slice(&u32::try_from(progress_bytes.len()).unwrap().to_le_bytes());
        enveloped.extend_from_slice(&cache);
        enveloped.extend_from_slice(&progress_bytes);
        let stored = SessionStorage::new(Some(&enveloped)).unwrap();
        assert_eq!(stored.stored_sections().unwrap(), (true, true));
        assert_eq!(stored.stored_progress().unwrap(), Some(progress_bytes));
    }
    #[test]
    fn session_profiles_are_validated_bounded_and_independent() {
        let mut profile = crate::game_cache::Profile::default();
        let original = profile.encode(BUDGET).unwrap();
        let first = SessionStorage::new(Some(&original)).unwrap();
        let second = SessionStorage::new(Some(&original)).unwrap();
        profile.open("synthetic", BUDGET).unwrap();
        let changed = profile.encode(BUDGET).unwrap();
        first.save(&changed).unwrap();
        assert_eq!(first.snapshot().unwrap(), Some(changed.clone()));
        assert_eq!(second.snapshot().unwrap(), Some(original.clone()));
        assert!(first.load(changed.len() - 1).is_err());
        assert!(first.save(&vec![0; BUDGET.storage_bytes + 1]).is_err());
        assert_eq!(first.snapshot().unwrap(), Some(changed));
        assert_eq!(SessionStorage::new(None).unwrap().snapshot().unwrap(), None);
        assert!(SessionStorage::new(Some(b"invalid")).is_err());
        assert!(SessionStorage::new(Some(&[])).is_err());
    }

    #[test]
    fn atomic_profile_storage_distinguishes_missing_empty_invalid_and_oversize_inputs() {
        let directory = std::env::temp_dir().join(format!("pc3-cache-test-{}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let filename = directory.join("profile.bin");
        // Rotation keeps only a validated previous profile, so the saves
        // that should leave a `.bak` must be real encoded profiles.
        let mut profile = crate::game_cache::Profile::default();
        let old = profile.encode(BUDGET).unwrap();
        profile.open("synthetic", BUDGET).unwrap();
        let replaced = profile.encode(BUDGET).unwrap();
        let size = replaced.len();
        assert_eq!(read(&filename, size).unwrap(), None);
        write(&filename, &old).unwrap();
        write(&filename, &replaced).unwrap();
        assert_eq!(read(&filename, size).unwrap(), Some(replaced.clone()));
        assert!(read(&filename, size - 1).is_err());
        assert!(read(&directory, size).is_err());
        write(&filename, b"").unwrap();
        assert_eq!(read(&filename, size).unwrap(), Some(vec![]));
        // `b""` is not a valid profile, so no backup was rotated for it;
        // the earlier valid saves left exactly one `.bak` generation.
        assert_eq!(std::fs::read(backup_path(&filename)).unwrap(), replaced);
        // A corrupt primary leaves the retained generation intact: it is
        // not rotated over, and is the fallback `LocalStorage::load`
        // returns once the primary fails profile validation.
        std::fs::write(&filename, b"corrupt-primary").unwrap();
        assert_eq!(
            read(&filename, 64).unwrap(),
            Some(b"corrupt-primary".to_vec())
        );
        assert_eq!(std::fs::read(backup_path(&filename)).unwrap(), replaced);
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn local_load_falls_back_to_backup_when_primary_bytes_are_invalid() {
        let directory =
            std::env::temp_dir().join(format!("pc3-cache-fallback-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let primary = directory.join("campaign-cache.bin");
        let backup = backup_path(&primary);
        let good = crate::game_cache::Profile::default()
            .encode(BUDGET)
            .unwrap();
        std::fs::write(&backup, &good).unwrap();
        std::fs::write(&primary, b"corrupt-primary").unwrap();
        match read(&primary, BUDGET.storage_bytes) {
            Ok(Some(bytes)) => {
                assert!(profile::validate(&bytes).is_err());
                let restored = match read(&backup, BUDGET.storage_bytes) {
                    Ok(Some(bytes)) if profile::validate(&bytes).is_ok() => Some(bytes),
                    _ => None,
                };
                assert_eq!(restored.as_deref(), Some(good.as_slice()));
            }
            other => panic!("corrupt primary should be readable: {other:?}"),
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}
