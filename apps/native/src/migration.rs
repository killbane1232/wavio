//! Read a single user-selected Wavio tree. Never keep a capability to the
//! original folder after the import, or address files by paths from metadata.
use crate::{app::Rustio, backend::Track, library::Library, worker::Group};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[cfg(target_os = "android")]
use crate::import_android::Folder;

pub struct Entry {
    pub key: String,
    pub path: PathBuf,
    pub size: Option<u64>,
}

#[cfg(not(target_os = "android"))]
pub struct Folder(pub PathBuf);

#[cfg(not(target_os = "android"))]
impl Folder {
    fn list(&self, cancel: &AtomicBool) -> Result<Vec<Entry>, String> {
        let root = self.0.canonicalize().map_err(|e| e.to_string())?;
        let mut pending = vec![root.clone()];
        let mut entries = Vec::new();
        while let Some(dir) = pending.pop() {
            for item in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Vec::new());
                }
                let item = item.map_err(|e| e.to_string())?;
                let kind = item.file_type().map_err(|e| e.to_string())?;
                let path = item.path();
                if kind.is_dir() {
                    if !ignored_folder(&path) {
                        pending.push(path);
                    }
                } else if kind.is_file() {
                    let relative = path.strip_prefix(&root).map_err(|e| e.to_string())?;
                    if let Some(key) = relative.to_str() {
                        entries.push(Entry {
                            key: key.to_owned(),
                            path: relative.into(),
                            size: item.metadata().ok().map(|m| m.len()),
                        });
                    }
                }
            }
        }
        Ok(entries)
    }

    fn open(&self, key: &str) -> io::Result<File> {
        let root = self.0.canonicalize()?;
        let path = root.join(key).canonicalize()?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        File::open(path)
    }
}

fn ignored_folder(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|n| n.to_str()),
        Some("artwork" | "prefetch" | ".thumbnails" | ".Trash" | "__MACOSX")
    )
}

fn is_audio(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "mp3"
            | "flac"
            | "m4a"
            | "aac"
            | "ogg"
            | "oga"
            | "opus"
            | "wav"
            | "wma"
            | "aiff"
            | "aif"
            | "alac"
            | "m4b"
            | "mp4"
            | "mp2"
            | "webm"
            | "mka"
            | "ape"
            | "wv"
    )
}

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Metadata {
    file: String,
    file_suffix: String,
    source_suffix: String,
    source_bit_rate: u32,
    source_sampling_rate: u32,
    id: String,
    title: String,
    artist: String,
    album: String,
    album_id: String,
    cover_art: String,
    genre: String,
    year: u32,
    duration: f64,
    track: u32,
    size: u64,
    path: String,
}

#[derive(Deserialize)]
struct Export {
    version: u8,
    tracks: Vec<Metadata>,
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 512
        && !matches!(id, "." | "..")
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

impl Metadata {
    fn hint(self) -> Track {
        let clean = |s: String| {
            s.chars()
                .filter(|c| !c.is_control())
                .take(1024)
                .collect::<String>()
        };
        Track {
            id: if safe_id(&self.id) {
                self.id
            } else {
                String::new()
            },
            title: clean(self.title),
            artist: clean(self.artist),
            album: clean(self.album),
            album_id: if safe_id(&self.album_id) {
                self.album_id
            } else {
                String::new()
            },
            cover: safe_id(&self.cover_art).then_some(self.cover_art),
            genre: clean(self.genre),
            year: self.year,
            track: self.track,
            suffix: [self.source_suffix, self.file_suffix]
                .into_iter()
                .find(|s| {
                    is_audio(Path::new(&format!("audio.{s}")))
                        && s.bytes().all(|c| c.is_ascii_alphanumeric())
                })
                .unwrap_or_default(),
            bitrate: self.source_bit_rate,
            sample_rate: self.source_sampling_rate,
            duration: self.duration.clamp(0., 31_536_000.).round() as u64,
            ..Default::default()
        }
    }
}

#[derive(Deserialize)]
struct Backup {
    version: u8,
    scoped: Vec<Scope>,
}
#[derive(Deserialize)]
struct Scope {
    scope: String,
    values: Stores,
}
#[derive(Deserialize)]
struct Stores {
    #[serde(rename = "offlineStore")]
    offline: Option<String>,
}
#[derive(Deserialize)]
struct OfflineStore {
    state: StoreState,
}
#[derive(Deserialize)]
struct StoreState {
    #[serde(rename = "downloadedTracks")]
    tracks: BTreeMap<String, serde_json::Value>,
}

// If a Wavio backup was copied alongside the media, use its offline index
// only. Arbitrary paths, authentication state and server settings are ignored.
#[derive(Default)]
struct Index {
    exported: HashMap<PathBuf, Metadata>,
    backup: HashMap<(String, PathBuf), Option<usize>>,
    metadata: Vec<Metadata>,
    restore: BTreeMap<String, Vec<Track>>,
    exports: HashSet<PathBuf>,
    warnings: usize,
}

impl Index {
    fn add_export(&mut self, parent: &Path, bytes: &[u8]) -> Result<(), ()> {
        let data: Export = serde_json::from_slice(bytes).map_err(|_| ())?;
        if data.version != 1 {
            return Err(());
        }
        for item in data.tracks {
            let name = Path::new(&item.file);
            if name.file_name() == Some(name.as_os_str()) && is_audio(name) {
                self.exported.insert(parent.join(name), item);
            }
        }
        Ok(())
    }

    fn add_backup(&mut self, bytes: &[u8]) -> Result<(), ()> {
        let data: Backup = serde_json::from_slice(bytes).map_err(|_| ())?;
        if !matches!(data.version, 1 | 2) {
            return Err(());
        }
        for scope in data.scoped {
            let Some(state) = scope.values.offline else {
                continue;
            };
            if !safe_id(&scope.scope) || self.restore.contains_key(&scope.scope) {
                continue;
            }
            let Ok(store) = serde_json::from_str::<OfflineStore>(&state) else {
                self.warnings += 1;
                continue;
            };
            let mut tracks = Vec::new();
            for (id, mut raw) in store.state.tracks {
                if let Some(fields) = raw.as_object_mut() {
                    fields.retain(|_, v| !v.is_null());
                }
                let Ok(mut item) = serde_json::from_value::<Metadata>(raw) else {
                    self.warnings += 1;
                    continue;
                };
                if item.id.is_empty() {
                    item.id = id;
                }
                if safe_id(&item.id) && scope.scope != "local_local" {
                    tracks.push(item.clone().hint());
                }
                let raw_path = std::mem::take(&mut item.path);
                let decoded = percent_encoding::percent_decode_str(&raw_path).decode_utf8_lossy();
                let path = Path::new(decoded.as_ref());
                let Some(name) = path.file_name() else {
                    continue;
                };
                let offset = self.metadata.len();
                // SAF names repeat across albums. Only use a basename on its
                // own if the index has exactly one match in the account.
                let mut tails = HashSet::from([PathBuf::from(name)]);
                if let Some((_, tail)) = decoded.rsplit_once(&format!("/{}/", scope.scope)) {
                    tails.insert(PathBuf::from(tail));
                }
                for tail in tails {
                    self.backup
                        .entry((scope.scope.clone(), tail))
                        .and_modify(|v| *v = None)
                        .or_insert(Some(offset));
                }
                self.metadata.push(item);
            }
            self.restore.insert(scope.scope, tracks);
        }
        Ok(())
    }

    fn load(&mut self, folder: &Folder, entry: &Entry) {
        let name = entry
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let exported = name == "wavio-offline.json";
        if !exported
            && !((name.starts_with("wavio-backup-") || name.starts_with("wavio-auto-backup-"))
                && name.ends_with(".json"))
        {
            return;
        }
        let parent = entry.path.parent().unwrap_or(Path::new(""));
        if exported {
            self.exports.insert(parent.to_owned());
        }
        const LIMIT: u64 = 64 * 1024 * 1024;
        let mut data = Vec::new();
        let result = folder
            .open(&entry.key)
            .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut data));
        if result.is_err()
            || data.len() as u64 > LIMIT
            || if exported {
                self.add_export(parent, &data).is_err()
            } else {
                self.add_backup(&data).is_err()
            }
        {
            self.warnings += 1;
        }
    }

    fn describe(&mut self, entry: &Entry) -> (String, Track, Option<u64>) {
        let path = &entry.path;
        let parent = path.parent().unwrap_or(Path::new(""));
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        let immediate = parent.file_name().and_then(|s| s.to_str());
        let exported = self.exports.contains(parent)
            || immediate.is_some_and(|s| s.starts_with("Wavio-Export-"));
        let known = parent
            .iter()
            .filter_map(|s| s.to_str())
            .find(|s| self.restore.contains_key(*s));
        let scope = if exported {
            parent.to_string_lossy().into_owned()
        } else {
            known
                .or_else(|| {
                    parent
                        .iter()
                        .filter_map(|s| s.to_str())
                        .find(|s| s.contains('_') && safe_id(s) && s.len() > 5)
                })
                .unwrap_or_default()
                .to_owned()
        };
        let single = self.restore.len() == 1 && scope.is_empty();
        let backup_scope = if single {
            self.restore.keys().next().unwrap()
        } else {
            &scope
        };
        let relative = if let Some(name) = known {
            path.iter()
                .skip_while(|part| **part != *std::ffi::OsStr::new(name))
                .skip(1)
                .collect::<PathBuf>()
        } else {
            path.to_owned()
        };
        let info = self.exported.remove(path).or_else(|| {
            if exported {
                return None;
            }
            self.backup
                .get(&(backup_scope.clone(), relative))
                .or_else(|| {
                    self.backup
                        .get(&(backup_scope.clone(), PathBuf::from(filename.as_ref())))
                })
                .copied()
                .flatten()
                .map(|pos| self.metadata[pos].clone())
        });
        if let Some(info) = info {
            let expected = (info.size > 0).then_some(info.size);
            return (scope, info.hint(), expected);
        }
        let mut hint = Track::default();
        // Internal Wavio downloads are flat <track id>.<ext>. Album exports
        // have human-readable names, which must never become server IDs.
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !exported
            && safe_id(stem)
            && (parent.as_os_str().is_empty()
                || (!scope.is_empty() && immediate == Some(scope.as_str()))
                || parent
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|s| s == "offline"))
        {
            hint.id = stem.to_owned();
        }
        (scope, hint, None)
    }
}

struct Candidate {
    entry: Entry,
    hint: Track,
    expected: Option<u64>,
}
pub struct Batch {
    pub label: String,
    pub bytes: u64,
    files: Vec<Candidate>,
}
impl Batch {
    pub fn count(&self) -> usize {
        self.files.len()
    }
}
pub struct Plan {
    folder: Folder,
    pub batches: Vec<Batch>,
    pub restores: Vec<(String, Vec<Track>)>,
    pub warnings: usize,
}

fn inspect(folder: Folder, cancel: &AtomicBool) -> Result<Plan, String> {
    let mut entries = folder.list(cancel)?;
    entries.retain(|entry| {
        entry
            .path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
            && !entry.path.ancestors().skip(1).any(ignored_folder)
    });
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let mut index = Index::default();
    for entry in entries.iter().rev() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        index.load(&folder, entry);
    }
    let mut groups = BTreeMap::<String, Batch>::new();
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !is_audio(&entry.path) {
            continue;
        }
        let (label, hint, expected) = index.describe(&entry);
        let batch = groups.entry(label.clone()).or_insert_with(|| Batch {
            label,
            bytes: 0,
            files: Vec::new(),
        });
        batch.bytes = batch
            .bytes
            .saturating_add(entry.size.or(expected).unwrap_or_default());
        batch.files.push(Candidate {
            entry,
            hint,
            expected,
        });
    }
    Ok(Plan {
        folder,
        batches: groups.into_values().collect(),
        restores: index
            .restore
            .into_iter()
            .filter(|(_, ts)| !ts.is_empty())
            .collect(),
        warnings: index.warnings,
    })
}

#[derive(Default, Debug)]
pub struct Summary {
    pub added: usize,
    pub skipped: usize,
    pub failed: usize,
    pub queued: usize,
    pub full: bool,
    pub cancelled: bool,
    pub ids: HashSet<String>,
}

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub done: AtomicUsize,
}

fn copy_batch(plan: Plan, selected: usize, library: Library, progress: Arc<Progress>) -> Summary {
    let mut result = Summary::default();
    let batch = plan
        .batches
        .into_iter()
        .nth(selected)
        .expect("selected import batch");
    for candidate in batch.files {
        if progress.cancel.load(Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
        let Candidate {
            entry,
            hint,
            expected,
        } = candidate;
        let id = hint.id.clone();
        let copied = if matches!((entry.size,expected),(Some(a),Some(b)) if a!=b) {
            Err("Incomplete download".to_owned())
        } else {
            plan.folder
                .open(&entry.key)
                .map_err(|e| e.to_string())
                .and_then(|file| {
                    library.import_download(
                        file,
                        entry.size.or(expected),
                        &entry.path,
                        hint,
                        &progress.cancel,
                    )
                })
        };
        match copied {
            Ok(Some(track)) => {
                result.ids.insert(track.id);
                result.added += 1;
            }
            Ok(None) => {
                if !id.is_empty() {
                    let _ = library.reassign(&id, crate::offline::Owner::User);
                    result.ids.insert(id);
                }
                result.skipped += 1;
            }
            Err(_) if progress.cancel.load(Ordering::Relaxed) => {
                result.cancelled = true;
                break;
            }
            Err(e) if e == "Storage full" => {
                result.full = true;
                break;
            }
            Err(_) => result.failed += 1,
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
    }
    result
}

#[derive(Default)]
pub enum Phase {
    #[default]
    Idle,
    Picking,
    Scanning,
    Ready(Plan),
    Copying(usize),
    Finished(Summary),
    Failed,
}

#[derive(Default)]
pub struct Import {
    pub phase: Phase,
    pub progress: Arc<Progress>,
}

impl Drop for Import {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

impl Rustio {
    pub fn scan_import(&mut self, folder: Folder) {
        self.migration = Import::default();
        self.migration.phase = Phase::Scanning;
        let progress = self.migration.progress.clone();
        self.jobs.run(
            Group::Transfers,
            move || inspect(folder, &progress.cancel),
            |app, result| {
                app.migration.phase = if app.migration.progress.cancel.load(Ordering::Relaxed) {
                    Phase::Idle
                } else {
                    result.map_or(Phase::Failed, Phase::Ready)
                };
            },
        );
    }

    pub fn import_batch(&mut self, selected: usize) {
        let Some(catalog) = self.catalog.as_ref() else {
            return;
        };
        let library = catalog.files.clone();
        let Phase::Ready(plan) = std::mem::take(&mut self.migration.phase) else {
            return;
        };
        let Some(batch) = plan.batches.get(selected) else {
            return;
        };
        self.migration.phase = Phase::Copying(batch.count());
        let progress = self.migration.progress.clone();
        self.jobs.run(
            Group::Transfers,
            move || copy_batch(plan, selected, library, progress),
            |app, mut summary| {
                app.account
                    .offline
                    .queued
                    .retain(|t| !summary.ids.contains(&t.id));
                app.account
                    .offline
                    .excluded
                    .retain(|id, _| !summary.ids.contains(id));
                app.downloading.retain(|id| !summary.ids.contains(id));
                summary.ids = Default::default();
                app.migration.phase = Phase::Finished(summary);
                app.refresh_downloads();
                app.covers = Default::default();
                app.resync_downloads();
                app.persist();
            },
        );
    }

    pub fn restore_backup(&mut self, selected: usize) {
        let Some(catalog) = self.catalog.as_ref().filter(|c| c.client.is_some()) else {
            return;
        };
        let Phase::Ready(plan) = std::mem::take(&mut self.migration.phase) else {
            return;
        };
        let Some((_, tracks)) = plan.restores.into_iter().nth(selected) else {
            return;
        };
        let existing: HashSet<_> = catalog.downloads.iter().map(|t| t.id.as_str()).collect();
        let mut result = Summary::default();
        for track in tracks {
            if existing.contains(track.id.as_str()) || !self.downloading.insert(track.id.clone()) {
                result.skipped += 1;
                continue;
            }
            self.account.offline.excluded.remove(&track.id);
            self.account.offline.queued.push_back(track);
            result.queued += 1;
        }
        self.migration.phase = Phase::Finished(result);
        self.resync_downloads();
        self.persist();
    }

    #[cfg(target_os = "android")]
    pub fn poll_import(&mut self) {
        if matches!(self.migration.phase, Phase::Picking)
            && let Some(result) = crate::import_android::poll()
        {
            match result {
                Ok(Some(folder)) => self.scan_import(folder),
                Ok(None) => self.migration.phase = Phase::Idle,
                Err(_) => self.migration.phase = Phase::Failed,
            }
        }
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use crate::catalog::Catalog;
    use serde_json::json;
    use std::fs;

    fn folder_plan(path: &Path) -> Plan {
        inspect(Folder(path.into()), &AtomicBool::new(false)).unwrap()
    }

    fn backup(scope: &str, tracks: serde_json::Value) -> serde_json::Value {
        let offline = json!({"state":{"downloadedTracks":tracks},"version":0});
        json!({"scope":scope, "values":{"offlineStore":offline.to_string()}})
    }

    fn save_backup(root: &Path, version: u32, scoped: serde_json::Value) {
        let data = json!({"version":version,"appVersion":"1.6.0","exportedAt":"2026-01-01",
            "global":{"auth":"not imported"},"scoped":scoped});
        fs::write(
            root.join("wavio-backup-20260101-000001.json"),
            data.to_string(),
        )
        .unwrap();
    }

    #[test]
    fn backup_remaps_legacy_paths_without_colliding_album_names() {
        let root = tempfile::tempdir().unwrap();
        let scoped = "server_alice";
        let base = root.path().join(scoped);
        for album in ["One", "Two"] {
            let album = base.join("Artist").join(album);
            fs::create_dir_all(&album).unwrap();
            fs::write(album.join("01 - Intro.mp3"), []).unwrap();
        }
        fs::write(base.join("old-id.FLAC"), []).unwrap();
        save_backup(
            root.path(),
            2,
            json!([backup(
                scoped,
                json!({
                    "a":{"id":"a","path":"content://docs/a/root%2Fserver_alice%2FArtist%2FOne%2F01%20-%20Intro.mp3","title":"One"},
                    "b":{"id":"b","path":"content://docs/a/root%2Fserver_alice%2FArtist%2FTwo%2F01%20-%20Intro.mp3","title":"Two"},
                    "newid":{"id":"newid","path":"file:///files/offline/server_alice/old-id.FLAC","title":"Track","genre":null,"duration":22.6},
                    "broken":{"year":"bad record"},
                })
            )]),
        );
        let plan = folder_plan(root.path());
        assert_eq!(plan.warnings, 1);
        assert_eq!(plan.batches.len(), 1);
        let batch = &plan.batches[0];
        assert_eq!(batch.label, scoped);
        assert_eq!(
            batch
                .files
                .iter()
                .map(|t| t.hint.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "b", "newid"]
        );
        assert_eq!(batch.files[2].hint.duration, 23);
        assert_eq!(plan.restores[0].1.len(), 3);
    }

    #[test]
    fn indexes_cannot_add_external_paths_or_overwrite_missing_bytes() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Wavio-Export-123");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("0001.mp3"), b"incomplete").unwrap();
        fs::write(folder.join("wavio-offline.json"),json!({"version":1,"tracks":[
            {"id":"1","file":"0001.mp3","size":20,"title":"Track","artist":"Artist","fileSuffix":"mp3"},
            {"id":"2","file":"../outside.mp3","size":20}
        ]}).to_string()).unwrap();
        fs::write(folder.join("other.tmp"), []).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&folder, folder.join("cycle")).unwrap();
        let plan = folder_plan(root.path());
        assert_eq!(plan.batches[0].count(), 1);
        assert_eq!(plan.batches[0].files[0].hint.title, "Track");
        let target = tempfile::tempdir().unwrap();
        let lib = Library::new(target.path(), "user");
        let summary = copy_batch(plan, 0, lib.clone(), Arc::default());
        assert_eq!(summary.failed, 1);
        assert!(lib.downloads().unwrap().is_empty());
        assert_eq!(fs::read(folder.join("0001.mp3")).unwrap(), b"incomplete");
    }

    #[test]
    fn raw_scope_selection_excludes_artwork_and_honors_cancel() {
        let root = tempfile::tempdir().unwrap();
        for user in ["server_alice", "server_bob"] {
            let scope = root.path().join("offline").join(user);
            fs::create_dir_all(scope.join("artwork")).unwrap();
            fs::write(scope.join("artwork/fake.aac"), []).unwrap();
            fs::write(scope.join("123456.m4a"), []).unwrap();
        }
        let plan = folder_plan(root.path());
        assert_eq!(plan.batches.len(), 2);
        for batch in &plan.batches {
            assert_eq!(batch.count(), 1);
            assert_eq!(batch.files[0].hint.id, "123456");
        }
        let progress = Arc::new(Progress::default());
        progress.cancel.store(true, Ordering::Relaxed);
        let library = Library::new(root.path(), "test");
        assert!(copy_batch(plan, 1, library, progress).cancelled);
    }

    #[test]
    fn backup_only_uses_current_server_queue_after_explicit_selection() {
        let root = tempfile::tempdir().unwrap();
        save_backup(
            root.path(),
            1,
            json!([
                backup(
                    "server_alice",
                    json!({
                        "1":{"id":"1","title":"Existing"},
                        "2":{"id":"2","title":"Remote","albumId":"a","sourceSuffix":"flac","size":400,
                            "path":"file:///offline/server_alice/2.flac","coverArt":"https://other.invalid/private"},
                        "3":{"id":"../unsafe","path":"file:///elsewhere"},
                    })
                ),
                backup("server_bob", json!({"x":{"id":"x","title":"Bob"}}))
            ]),
        );
        let mut app = Rustio::new(egui::Context::default(), root.path().into(), "ru");
        app.offline = true;
        app.catalog=Some(Catalog{
            client:Some(serde_json::from_value(json!({"base":"https://server.example","kind":"navidrome","username":"alice","credentials":{"ApiKey":"fixture"}})).unwrap()),
            files:Library::new(root.path(),"current"),
            tracks:Arc::default(),
            downloads:Arc::new(vec![Track{id:"1".into(),..Default::default()}]),
        });
        for _ in 0..2 {
            let plan = folder_plan(root.path());
            assert!(plan.batches.is_empty());
            assert_eq!(plan.restores.len(), 2);
            app.migration.phase = Phase::Ready(plan);
            assert!(!app.downloading.contains("x"));
            app.restore_backup(0);
            let queue = &app.account.offline.queued;
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].id, "2");
            assert_eq!(queue[0].suffix, "flac");
            assert_eq!(queue[0].cover, None);
            assert_eq!(app.client().unwrap().username(), "alice");
            assert!(app.account.streams.is_empty());
        }
    }
}
