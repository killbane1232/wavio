use super::{Library, Source};
use crate::backend::{Stream, Track};
use crate::offline::{CachePolicy, Owner, Settings};
use reqwest::{StatusCode, blocking::Client, header::CONTENT_TYPE, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

pub(super) const COVER_LIMIT: u64 = 12 * 1024 * 1024;

#[derive(Debug)]
pub(super) struct Downloads {
    dir: PathBuf,
    // Serialize disk mutations and refreshes independently of the playback lookup table.
    disk: Mutex<()>,
    index: Mutex<Option<HashMap<String, Entry>>>,
}

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    cover: Option<String>,
    lossy: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct Record {
    #[serde(flatten)]
    track: Track,
    #[serde(default)]
    owner: Owner,
    // Track holds source metadata for the player, even when the file on disk
    // is a transcoded copy. Legacy downloads have no format and were all raw.
    #[serde(default)]
    format: String,
    #[serde(default)]
    cache_profile: Option<(String, u32)>,
}
impl Record {
    fn filename(&self) -> String {
        let ext = if self.format.is_empty() || self.format == "raw" {
            &self.track.suffix
        } else {
            &self.format
        };
        if !ext.is_empty() && ext.len() <= 10 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            format!("audio.{ext}")
        } else {
            "audio.bin".into()
        }
    }
    fn entry(&self, dir: &Path) -> Entry {
        let source = self.track.suffix.to_ascii_lowercase();
        let lossless = matches!(
            source.as_str(),
            "flac" | "wav" | "aif" | "aiff" | "alac" | "ape" | "wv"
        );
        Entry {
            path: dir.join(self.filename()),
            cover: self.track.cover.clone(),
            lossy: lossless && matches!(self.format.as_str(), "mp3" | "aac" | "opus"),
        }
    }
}

struct Cancellable<R, F> {
    stream: R,
    active: F,
    remaining: u64,
}

impl<R: Read, F: Fn() -> bool> Read for Cancellable<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !(self.active)() {
            return Err(io::Error::other("Cancelled"));
        }
        let limit = self.remaining.saturating_add(1).min(buf.len() as u64) as usize;
        let n = self.stream.read(&mut buf[..limit])?;
        self.remaining = self
            .remaining
            .checked_sub(n as u64)
            .ok_or_else(|| io::Error::other("Prefetch budget exceeded"))?;
        Ok(n)
    }
}

fn digest(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}

fn error(e: io::Error) -> String {
    e.to_string()
}

fn playable(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

fn audio_request(stream: &Stream) -> Result<reqwest::blocking::Response, String> {
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1800))
        .redirect(Policy::none())
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let mut request = client.get(&stream.url);
    for (key, value) in &stream.headers {
        request = request.header(key, value);
    }
    let response = crate::transport::send(request.timeout(Duration::from_secs(1800)))
        .map_err(|e| e.without_url().to_string())?;
    if response.status() != StatusCode::OK {
        return Err(format!("Download failed (HTTP {})", response.status()));
    }
    let mime = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_lowercase();
    if mime.starts_with("text/") || mime.contains("json") || mime.contains("xml") {
        return Err("The server returned a document instead of audio".into());
    }
    Ok(response)
}

impl Downloads {
    pub fn new(root: &Path, scope: &str) -> Self {
        Self {
            dir: root.join("downloads").join(digest(scope)),
            disk: Mutex::default(),
            index: Mutex::default(),
        }
    }

    fn entry(&self, id: &str) -> PathBuf {
        self.dir.join(digest(id))
    }

    fn cover(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{}.cover", digest(id)))
    }

    fn track_in(&self, path: &Path) -> Option<Record> {
        let json = path.join("track.json");
        if !path.symlink_metadata().ok()?.is_dir() || !json.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let record: Record = crate::storage::read(&json)?;
        let track = &record.track;
        (self.entry(&track.id) == path && playable(&path.join(record.filename()))).then_some(record)
    }

    fn list(&self) -> io::Result<Vec<Record>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut tracks = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() || entry.file_name().len() != 64 {
                continue;
            }
            if let Some(track) = self.track_in(&entry.path()) {
                tracks.push((entry.metadata()?.modified().ok(), track));
            }
        }
        tracks.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| x.track.id.cmp(&y.track.id)));
        Ok(tracks.into_iter().map(|(_, t)| t).collect())
    }

    fn lookup(&self, id: &str) -> Option<Entry> {
        let guard = self.index.lock().ok()?;
        if let Some(index) = guard.as_ref() {
            let item = index.get(id)?.clone();
            drop(guard);
            return playable(&item.path).then_some(item);
        }
        drop(guard);
        let dir = self.entry(id);
        let record = self.track_in(&dir)?;
        Some(record.entry(&dir))
    }

    #[cfg(test)]
    fn path(&self, id: &str) -> Option<PathBuf> {
        self.lookup(id).map(|e| e.path)
    }

    #[cfg(test)]
    fn store(
        &self,
        track: &Track,
        input: impl Read,
        length: Option<u64>,
        cover: Option<&[u8]>,
    ) -> io::Result<()> {
        self.store_record(
            &Record {
                track: track.clone(),
                owner: Owner::User,
                format: "raw".into(),
                cache_profile: None,
            },
            input,
            length,
            cover,
            || true,
        )
    }

    fn store_record(
        &self,
        record: &Record,
        input: impl Read,
        length: Option<u64>,
        cover: Option<&[u8]>,
        active: impl Fn() -> bool,
    ) -> io::Result<()> {
        let track = &record.track;
        fs::create_dir_all(&self.dir)?;
        let stage = tempfile::tempdir_in(&self.dir)?;
        let mut output = File::create(stage.path().join(record.filename()))?;
        let limit = length.map_or(u64::MAX, |n| n.saturating_add(1));
        let size = io::copy(&mut input.take(limit), &mut output)?;
        if size == 0 || length.is_some_and(|expected| size != expected) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete download",
            ));
        }
        output.sync_all()?;
        crate::storage::write(&stage.path().join("track.json"), record)?;
        let _disk = self.disk.lock().unwrap();
        if !active() {
            return Err(io::Error::other("Cancelled"));
        }
        let target = self.entry(&track.id);
        if let (Some(id), Some(bytes)) = (track.cover.as_deref(), cover)
            && !bytes.is_empty()
            && bytes.len() as u64 <= COVER_LIMIT
        {
            let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
            file.write_all(bytes)?;
            file.persist(self.cover(id))?;
        }
        // Only publish complete directories. A cancelled write cannot replace a playable copy.
        let saved = self.track_in(&target);
        if saved.is_none() {
            // A picked folder can contain unrelated files. Recover an orphaned
            // metadata file, but never recursively delete an unknown directory.
            if let Ok(meta) = target.symlink_metadata() {
                if !meta.is_dir() {
                    return Err(io::Error::from(io::ErrorKind::AlreadyExists));
                }
                let json = target.join("track.json");
                if let Some(old) = crate::storage::read::<Record>(&json)
                    && old.track.id == track.id
                {
                    fs::remove_file(json)?;
                }
                fs::remove_dir(&target)?;
            }
            fs::rename(stage.path(), &target)?;
        }
        if let Some(index) = self.index.lock().unwrap().as_mut() {
            index.insert(
                track.id.clone(),
                saved.as_ref().unwrap_or(record).entry(&target),
            );
        }
        Ok(())
    }

    fn remove(&self, id: &str, automatic: bool) -> Result<bool, String> {
        let _disk = self.disk.lock().unwrap();
        let dir = self.entry(id);
        let Some(record) = self.track_in(&dir) else {
            return Ok(false);
        };
        if automatic && record.owner == Owner::User {
            return Ok(false);
        }
        fs::remove_file(dir.join(record.filename())).map_err(error)?;
        fs::remove_file(dir.join("track.json")).map_err(error)?;
        let _ = fs::remove_dir(dir);
        let mut index = self.index.lock().unwrap();
        if let Some(index) = index.as_mut() {
            index.remove(id);
        }
        if let Some(cover) = record.track.cover
            && self.cover(&cover).is_file()
        {
            let unused = if let Some(index) = index.as_ref() {
                !index.values().any(|e| e.cover.as_deref() == Some(&cover))
            } else {
                self.list().is_ok_and(|list| {
                    !list
                        .iter()
                        .any(|r| r.track.cover.as_deref() == Some(&cover))
                })
            };
            if unused {
                let _ = fs::remove_file(self.cover(&cover));
            }
        }
        Ok(true)
    }

    fn receive(
        &self,
        record: &Record,
        stream: &Stream,
        cover: Option<&[u8]>,
        max: u64,
        active: impl Fn() -> bool,
    ) -> Result<(), String> {
        if !active() {
            return Err("Cancelled".into());
        }
        let response = audio_request(stream)?;
        let length = response.content_length();
        if length.is_some_and(|n| n > max) {
            return Err("Prefetch budget exceeded".into());
        }
        let input = Cancellable {
            stream: response,
            active: &active,
            remaining: max,
        };
        self.store_record(record, input, length, cover, &active)
            .map_err(error)
    }
}

impl Library {
    pub fn configure_folders(&mut self, root: &Path, settings: &Settings) {
        let mut paths = vec![root.to_path_buf()];
        for dir in settings.folders.iter().chain(settings.location.iter()) {
            if !dir.is_absolute() {
                continue;
            }
            // Keep files saved by the previous preview available alongside
            // new downloads, without renaming a user-selected folder.
            for path in [dir.join("Rustio"), dir.join("Wavio")] {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        if let Some(location) = &settings.location
            && let Some(i) = paths.iter().position(|p| p == &location.join("Rustio"))
        {
            paths.swap(i, 0);
        }
        let mut stores: Vec<_> = paths
            .into_iter()
            .map(|dir| {
                let d = Downloads::new(&dir, &self.scope);
                std::iter::once(&self.downloads)
                    .chain(&self.other_folders)
                    .find(|s| s.dir == d.dir)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(d))
            })
            .collect();
        self.downloads = stores.remove(0);
        self.other_folders = stores;
    }

    fn stores(&self) -> impl Iterator<Item = &Downloads> {
        std::iter::once(&self.downloads)
            .chain(&self.other_folders)
            .map(Arc::as_ref)
    }

    pub fn downloads(&self) -> Result<Vec<Track>, String> {
        let mut seen = HashSet::new();
        let mut tracks = Vec::new();
        for store in self.stores() {
            let _disk = store.disk.lock().unwrap();
            let entries = match store.list() {
                Ok(list) => list,
                Err(_) if !self.other_folders.is_empty() => continue,
                Err(e) => return Err(error(e)),
            };
            let mut index = HashMap::with_capacity(entries.len());
            for record in entries {
                let entry = record.entry(&store.entry(&record.track.id));
                let t = record.track;
                index.insert(t.id.clone(), entry);
                if seen.insert(t.id.clone()) {
                    tracks.push(t);
                }
            }
            *store.index.lock().unwrap() = Some(index);
        }
        Ok(tracks)
    }

    pub fn owners(&self) -> Result<Vec<(String, Owner)>, String> {
        let mut result = Vec::new();
        for store in self.stores() {
            let _disk = store.disk.lock().unwrap();
            result.extend(
                store
                    .list()
                    .map_err(error)?
                    .into_iter()
                    .map(|r| (r.track.id, r.owner)),
            );
        }
        Ok(result)
    }

    pub fn reassign(&self, id: &str, new: Owner) -> Result<(), String> {
        for store in self.stores() {
            let _disk = store.disk.lock().unwrap();
            let dir = store.entry(id);
            if let Some(mut item) = store.track_in(&dir) {
                if item.owner != Owner::User {
                    item.owner = new;
                    crate::storage::write(&dir.join("track.json"), &item).map_err(error)?;
                }
                break;
            }
        }
        Ok(())
    }

    pub fn room_for_download(&self, cache: bool) -> bool {
        let dir = if cache {
            &self.prefetch.dir
        } else {
            &self.downloads.dir
        };
        #[cfg(unix)]
        if let Some(folder) = dir.ancestors().find(|p| p.exists())
            && let Ok(info) = rustix::fs::statvfs(folder)
        {
            return info.f_bavail.saturating_mul(info.f_frsize) > 128 * 1024 * 1024;
        }
        true
    }

    pub fn download(
        &self,
        track: Track,
        stream: &Stream,
        cover: Option<&[u8]>,
        owner: Owner,
        format: String,
        active: impl Fn() -> bool,
    ) -> Result<(), String> {
        if self.stores().any(|s| s.lookup(&track.id).is_some()) {
            if owner == Owner::User {
                self.reassign(&track.id, owner)?;
            }
            return Ok(());
        }
        if !self.room_for_download(false) {
            return Err("Storage full".into());
        }
        self.downloads.receive(
            &Record {
                track,
                owner,
                format,
                cache_profile: None,
            },
            stream,
            cover,
            u64::MAX,
            active,
        )
    }

    pub fn release(&self, id: &str, automatic: bool) -> Result<(), String> {
        for store in self.stores() {
            if store.remove(id, automatic)? {
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn remove(&self, id: &str) -> Result<(), String> {
        self.release(id, false)
    }

    pub fn trim_cache(
        &self,
        budget: u64,
        plays: &HashMap<String, u64>,
        keep: &[String],
    ) -> Result<(usize, u64), String> {
        let mut entries = Vec::new();
        let mut size = 0;
        for r in self.prefetch.list().map_err(error)? {
            let path = self.prefetch.entry(&r.track.id).join(r.filename());
            let Ok(meta) = path.metadata() else {
                continue;
            };
            let len = meta.len();
            entries.push((r.track.id, len));
            size += len;
        }
        entries.sort_by_cached_key(|(id, _)| {
            (
                keep.iter().position(|k| k == id).unwrap_or(usize::MAX),
                std::cmp::Reverse(plays.get(id).copied().unwrap_or_default()),
            )
        });
        while size > budget {
            let Some((id, len)) = entries.pop() else {
                break;
            };
            self.prefetch.remove(&id, false)?;
            size -= len;
        }
        Ok((entries.len(), size))
    }
    pub fn cache_track(
        &self,
        track: Track,
        stream: &Stream,
        max: u64,
        profile: (&str, u32),
        active: impl Fn() -> bool,
    ) -> Result<(), String> {
        if !active() || !self.room_for_download(true) {
            return Ok(());
        }
        // The only caller has already skipped compatible cached copies.
        self.prefetch.remove(&track.id, false)?;
        let (format, rate) = profile;
        self.prefetch.receive(
            &Record {
                track,
                owner: Owner::Library,
                format: if format == "raw" && rate > 0 {
                    "mp3".into()
                } else {
                    format.into()
                },
                cache_profile: Some((format.into(), rate)),
            },
            stream,
            None,
            max,
            active,
        )
    }

    pub fn stream(&self, track: &Track) -> Option<Stream> {
        self.playable_stream(track, false, CachePolicy::Disabled)
    }

    pub fn playable_stream(
        &self,
        track: &Track,
        prefer_stream: bool,
        policy: CachePolicy<'_>,
    ) -> Option<Stream> {
        let saved = self
            .stores()
            .find_map(|s| s.lookup(&track.id))
            .filter(|file| !(prefer_stream && file.lossy))
            .map(|file| file.path);
        if let Some(path) = saved.or_else(|| {
            let dir = self.prefetch.entry(&track.id);
            if matches!(policy, CachePolicy::Disabled) {
                return None;
            }
            let record = self.prefetch.track_in(&dir)?;
            if let CachePolicy::Quality(format, rate) = policy
                && !record
                    .cache_profile
                    .as_ref()
                    .is_some_and(|(f, b)| f == format && *b == rate)
            {
                return None;
            }
            Some(dir.join(record.filename()))
        }) {
            return Some(Stream {
                url: Url::from_file_path(path).ok()?.into(),
                headers: Vec::new(),
            });
        }
        let path = self.source.parse_id(&track.id, "local-track:")?;
        match &self.source {
            Source::Server => None,
            Source::Local(root) => {
                let file = root.join(path).canonicalize().ok()?;
                if !file.starts_with(root) || !file.is_file() {
                    return None;
                }
                Some(Stream {
                    url: Url::from_file_path(file).ok()?.into(),
                    headers: Vec::new(),
                })
            }
            Source::WebDav(share) => share.stream(&path),
        }
    }

    pub fn cover(&self, id: &str) -> Option<Vec<u8>> {
        for store in self.stores() {
            let path = store.cover(id);
            if playable(&path)
                && let Ok(file) = File::open(path)
                && file.metadata().ok()?.len() <= COVER_LIMIT
            {
                let mut bytes = Vec::new();
                file.take(COVER_LIMIT).read_to_end(&mut bytes).ok()?;
                return Some(bytes);
            }
        }
        self.source.artwork(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            suffix: "../../bad".into(),
            cover: Some("../art".into()),
            ..Default::default()
        }
    }

    #[test]
    fn failed_copy_never_publishes_partial_metadata_or_replaces_completed_copy() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path(), "a");
        let song = track("1");
        assert!(
            library
                .downloads
                .store(&song, &b"x"[..], Some(2), None)
                .is_err()
        );
        assert!(library.downloads().unwrap().is_empty());
        library
            .downloads
            .store(&song, &b"ok"[..], Some(2), None)
            .unwrap();
        assert!(
            library
                .downloads
                .store(&song, io::empty(), None, None)
                .is_err()
        );
        assert_eq!(library.downloads().unwrap(), vec![song.clone()]);
        assert_eq!(
            fs::read(library.downloads.path(&song.id).unwrap()).unwrap(),
            b"ok"
        );
    }

    #[test]
    fn large_streams_preserve_the_first_committed_suffix_and_detect_lost_files() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path(), "a");
        let mut song = track("1");
        song.suffix = "flac".into();
        assert!(library.downloads().unwrap().is_empty());
        let size = 8 * 1024 * 1024 + 17;
        library
            .downloads
            .store(&song, io::repeat(0).take(size), Some(size), None)
            .unwrap();
        song.suffix = "ogg".into();
        library
            .downloads
            .store(&song, &b"x"[..], Some(1), None)
            .unwrap();
        let path = library.downloads.path(&song.id).unwrap();
        assert_eq!(path.extension().unwrap(), "flac");
        assert_eq!(path.metadata().unwrap().len(), size);
        fs::remove_file(path).unwrap();
        assert!(library.stream(&song).is_none());
        assert!(library.downloads().unwrap().is_empty());
        // A claimed short body cannot force us to copy an unbounded response.
        assert!(
            library
                .downloads
                .store(&song, io::repeat(0).take(size), Some(1), None)
                .is_err()
        );
        assert!(library.downloads().unwrap().is_empty());
    }

    #[test]
    fn hostile_ids_are_scoped_and_shared_covers_survive_individual_removal() {
        let root = tempfile::tempdir().unwrap();
        let a = Library::new(root.path(), "../../a");
        let b = Library::new(root.path(), "../../b");
        let songs = [track("/../1"), track("/../2")];
        for song in &songs {
            a.downloads
                .store(song, &b"fixture"[..], None, Some(b"art"))
                .unwrap();
            let url = Url::parse(&a.stream(song).unwrap().url).unwrap();
            assert!(url.to_file_path().unwrap().starts_with(root.path()));
            assert!(b.stream(song).is_none());
        }
        let restored = Library::new(root.path(), "../../a");
        assert_eq!(restored.downloads().unwrap().len(), 2);
        restored.remove(&songs[0].id).unwrap();
        assert!(restored.stream(&songs[0]).is_none());
        assert!(restored.stream(&songs[1]).is_some());
        assert_eq!(restored.cover("../art").unwrap(), b"art");
        assert!(b.cover("../art").is_none());
        restored.remove(&songs[1].id).unwrap();
        assert!(restored.cover("../art").is_none());
    }
    fn fixture(id: &str, owner: Owner) -> Record {
        Record {
            track: Track {
                suffix: "flac".into(),
                ..track(id)
            },
            owner,
            format: "mp3".into(),
            cache_profile: None,
        }
    }

    #[test]
    fn existing_external_downloads_remain_playable_after_rename() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let old = Library::new(other.path().join("Wavio"), "a");
        old.downloads
            .store(&track("old"), &b"DATA"[..], None, None)
            .unwrap();
        let mut files = Library::new(root.path(), "a");
        files.configure_folders(
            root.path(),
            &Settings {
                location: Some(other.path().into()),
                ..Default::default()
            },
        );
        assert!(files.stream(&track("old")).is_some());
        assert!(files.downloads.dir.starts_with(other.path().join("Rustio")));
        assert_eq!(files.downloads().unwrap().len(), 1);
    }

    #[test]
    fn offline_folders_and_owners_survive_reconfiguration() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut files = Library::new(root.path(), "a");
        files
            .downloads
            .store(&track("old"), &b"DATA"[..], None, None)
            .unwrap();
        // Pre-migration metadata has no source or output format.
        crate::storage::write(
            &files.downloads.entry("old").join("track.json"),
            &track("old"),
        )
        .unwrap();
        let mut settings = Settings {
            location: Some(other.path().into()),
            folders: vec![other.path().into()],
            ..Default::default()
        };
        files.configure_folders(root.path(), &settings);
        let item = fixture("auto", Owner::Rule);
        files
            .downloads
            .store_record(&item, &b"DATA"[..], Some(4), None, || true)
            .unwrap();
        assert!(
            files
                .downloads
                .path("auto")
                .unwrap()
                .starts_with(other.path())
        );
        let mut files = Library::new(root.path(), "a");
        settings.location = None;
        files.configure_folders(root.path(), &settings);
        assert_eq!(files.downloads().unwrap().len(), 2);
        files.release("old", true).unwrap();
        assert!(files.stream(&track("old")).is_some());
        files.reassign("auto", Owner::Library).unwrap();
        assert!(
            files
                .owners()
                .unwrap()
                .contains(&("auto".into(), Owner::Library))
        );
        files.reassign("auto", Owner::User).unwrap();
        files.reassign("auto", Owner::Rule).unwrap();
        files.release("auto", true).unwrap();
        assert!(
            files
                .owners()
                .unwrap()
                .contains(&("auto".into(), Owner::User))
        );
        let mut other_account = Library::new(root.path(), "b");
        other_account.configure_folders(root.path(), &settings);
        assert!(other_account.downloads().unwrap().is_empty());
    }
    #[test]
    fn offline_cache_is_separate_quality_sensitive_and_bounded() {
        let root = tempfile::tempdir().unwrap();
        let files = Library::new(root.path(), "a");
        let downloaded = fixture("manual", Owner::User);
        files
            .downloads
            .store_record(&downloaded, &b"DATA"[..], Some(4), None, || true)
            .unwrap();
        assert!(
            files
                .playable_stream(&downloaded.track, true, CachePolicy::Disabled)
                .is_none()
        );
        assert!(
            files
                .stream(&downloaded.track)
                .unwrap()
                .url
                .ends_with("audio.mp3")
        );
        assert_eq!(files.downloads().unwrap()[0].suffix, "flac");
        for id in ["one", "two", "three"] {
            let record = Record {
                cache_profile: Some(("mp3".into(), 128)),
                ..fixture(id, Owner::Library)
            };
            files
                .prefetch
                .store_record(&record, &b"DATA"[..], Some(4), None, || true)
                .unwrap();
        }
        let plays = HashMap::from([("one".into(), 10)]);
        assert_eq!(
            files.trim_cache(8, &plays, &["three".into()]).unwrap(),
            (2, 8)
        );
        assert!(
            files
                .playable_stream(&track("one"), true, CachePolicy::Quality("mp3", 128))
                .is_some()
        );
        assert!(
            files
                .playable_stream(&track("one"), true, CachePolicy::Quality("raw", 0))
                .is_none()
        );
        assert!(
            files
                .playable_stream(&track("three"), true, CachePolicy::Offline)
                .is_some()
        );
        assert!(
            files
                .playable_stream(&track("two"), true, CachePolicy::Offline)
                .is_none()
        );
        assert_eq!(files.trim_cache(0, &plays, &[]).unwrap(), (0, 0));
        assert_eq!(files.downloads().unwrap().len(), 1);
    }
    #[test]
    fn offline_cancelled_or_oversize_response_is_never_committed() {
        let root = tempfile::tempdir().unwrap();
        let files = Library::new(root.path(), "a");
        let record = fixture("cancel", Owner::Library);
        let source = Cancellable {
            stream: &b"TOO LARGE"[..],
            active: || true,
            remaining: 4,
        };
        assert!(
            files
                .prefetch
                .store_record(&record, source, None, None, || true)
                .is_err()
        );
        assert!(
            files
                .prefetch
                .store_record(&record, &b"DATA"[..], Some(4), None, || false)
                .is_err()
        );
        assert!(files.prefetch.list().unwrap().is_empty());
    }
}
