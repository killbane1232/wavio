use super::{Library, Source, scan};
use crate::backend::{Stream, Track};
use crate::offline::{CachePolicy, Owner, Settings};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use reqwest::{StatusCode, blocking::Client, header::CONTENT_TYPE, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use url::Url;

pub(super) const COVER_LIMIT: u64 = 12 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum DownloadError {
    Document {
        kind: &'static str,
        code: Option<u32>,
    },
    Other(String),
}

impl<T: Into<String>> From<T> for DownloadError {
    fn from(value: T) -> Self {
        Self::Other(value.into())
    }
}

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
    if matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    ) {
        return "Storage full".into();
    }
    e.to_string()
}

fn playable(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
}

// Read the container from the staged bytes. A download can be transcoded
// even when its original filename and the server metadata still say FLAC.
fn imported_format(
    file: &Path,
    path: &Path,
    hint: &mut Track,
) -> Result<(String, Option<TaggedFile>), String> {
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut source = File::open(file).map_err(error)?;
    if let Ok(tagged) = lofty::read_from(&mut source)
        && (tagged
            .properties()
            .sample_rate()
            .is_some_and(|rate| rate > 0)
            || !tagged.properties().duration().is_zero())
    {
        let kind = tagged.file_type();
        let format = if FileType::from_ext(&extension) == Some(kind) {
            extension
        } else {
            match kind {
                FileType::Aac => "aac",
                FileType::Aiff => "aiff",
                FileType::Ape => "ape",
                FileType::Flac => "flac",
                FileType::Mpeg => "mp3",
                FileType::Mp4 => "m4a",
                FileType::Opus => "opus",
                FileType::Vorbis => "ogg",
                FileType::Wav => "wav",
                FileType::WavPack => "wv",
                _ => return Err("Invalid audio".into()),
            }
            .into()
        };
        return Ok((format, Some(tagged)));
    }

    // Require a recognizable audio stream even for containers outside Lofty.
    let rate = match extension.as_str() {
        "webm" | "mka" => matroska_rate(File::open(file).map_err(error)?),
        "wma" => asf_rate(source),
        _ => None,
    }
    .ok_or("Invalid audio")?;
    if hint.sample_rate == 0 {
        hint.sample_rate = rate;
    }
    Ok((extension, None))
}

fn matroska_rate(file: File) -> Option<u32> {
    use symphonia::core::{io::MediaSourceStream, probe::Hint};
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &Default::default(),
            &Default::default(),
        )
        .ok()?
        .format;
    let (id, rate) = format.tracks().iter().find_map(|track| {
        let rate = track.codec_params.sample_rate?;
        (rate > 0).then_some((track.id, rate))
    })?;
    for _ in 0..256 {
        let packet = format.next_packet().ok()?;
        if packet.track_id() == id && !packet.buf().is_empty() {
            return Some(rate);
        }
    }
    None
}

// ASF 01.20.05, sections 3, 9.1 and 10. Only inspect the fixed header,
// Stream Properties and WAVEFORMATEX. Skip artwork and unknown objects by
// their bounded lengths instead of buffering the header or media packets.
fn asf_rate(mut file: File) -> Option<u32> {
    use std::io::{Seek, SeekFrom};
    const HEADER: [u8; 16] = 0x3026b275_8e66_cf11_a6d9_00aa0062ce6cu128.to_be_bytes();
    const STREAM: [u8; 16] = 0x9107dcb7_b7a9_cf11_8ee6_00c00c205365u128.to_be_bytes();
    const AUDIO: [u8; 16] = 0x409e69f8_4d5b_cf11_a8fd_00805f5c442bu128.to_be_bytes();
    let mut header = [0; 30];
    file.rewind().ok()?;
    file.read_exact(&mut header).ok()?;
    let end = u64::from_le_bytes(header[16..24].try_into().ok()?);
    if header[..16] != HEADER || end >= file.metadata().ok()?.len() {
        return None;
    }
    let count = u32::from_le_bytes(header[24..28].try_into().ok()?);
    let mut pos = 30;
    for _ in 0..count.min(4096) {
        let mut object = [0; 24];
        file.seek(SeekFrom::Start(pos)).ok()?;
        file.read_exact(&mut object).ok()?;
        let size = u64::from_le_bytes(object[16..].try_into().ok()?);
        pos = pos.checked_add(size)?;
        if size < 24 || pos > end {
            return None;
        }
        if object[..16] == STREAM && size >= 96 {
            let mut props = [0; 72];
            file.read_exact(&mut props).ok()?;
            if props[..16] == AUDIO {
                let channels = u16::from_le_bytes(props[56..58].try_into().ok()?);
                let rate = u32::from_le_bytes(props[58..62].try_into().ok()?);
                return (channels > 0 && rate > 0).then_some(rate);
            }
        }
    }
    None
}

fn audio_request(stream: &Stream) -> Result<reqwest::blocking::Response, String> {
    let client = Client::builder()
        .user_agent(format!("Rustio/{}", crate::release::VERSION))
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
    Ok(response)
}

fn json_error(body: &[u8]) -> Option<u32> {
    let response: serde_json::Value = serde_json::from_slice(body).ok()?;
    let code = &response["subsonic-response"]["error"]["code"];
    code.as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .or_else(|| code.as_str()?.parse().ok())
}

fn xml_error(body: &[u8]) -> Option<u32> {
    let doc = roxmltree::Document::parse(std::str::from_utf8(body).ok()?).ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("subsonic-response") {
        return None;
    }
    root.children()
        .find(|node| node.has_tag_name("error"))?
        .attribute("code")?
        .parse()
        .ok()
}

fn audio_header(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"ID3") {
        return bytes.len() >= 10
            && matches!(bytes[3], 2..=4)
            && bytes[6..10].iter().all(|n| *n < 128);
    }
    // Lofty's quick probe also accepts the text "MAC" and the UTF-16LE BOM.
    !bytes.starts_with(b"\xff\xfe")
        && FileType::from_buffer(bytes).is_some()
        && bytes
            .iter()
            .take(64)
            .any(|b| matches!(b, 0..=8 | 14..=31 | 127..=255))
}

fn checked_audio(mut input: impl Read, mime: &str) -> Result<impl Read, DownloadError> {
    // Subsonic failures can arrive with HTTP 200. Replay the prefix through
    // the same copy as the rest of the response, even for chunked streams.
    let mut prefix = Vec::new();
    input
        .by_ref()
        .take(8192)
        .read_to_end(&mut prefix)
        .map_err(error)?;
    let body = prefix
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(&prefix)
        .trim_ascii_start();
    let mime = mime
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let starts = |tag: &[u8]| {
        body.get(..tag.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(tag))
    };
    let (kind, code) = match body.first() {
        Some(b'{' | b'[') => ("JSON", json_error(body)),
        Some(b'<') if starts(b"<html") || starts(b"<!doctype html") => ("HTML", None),
        Some(b'<')
            if mime == "text/html" && !starts(b"<?xml") && !starts(b"<subsonic-response") =>
        {
            ("HTML", None)
        }
        Some(b'<') => ("XML", xml_error(body)),
        _ => {
            let kind = match mime.as_str() {
                "text/html" => Some("HTML"),
                _ if mime.ends_with("json") => Some("JSON"),
                _ if mime.ends_with("xml") => Some("XML"),
                _ if mime.starts_with("text/") => Some("text"),
                _ => None,
            };
            let Some(kind) = kind.filter(|_| !audio_header(&prefix)) else {
                return Ok(io::Cursor::new(prefix).chain(input));
            };
            (kind, None)
        }
    };
    Err(DownloadError::Document { kind, code })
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
        self.publish(stage.path(), record, cover, active, false)
            .map(|_| ())
    }

    fn publish(
        &self,
        stage: &Path,
        record: &Record,
        cover: Option<&[u8]>,
        active: impl Fn() -> bool,
        importing: bool,
    ) -> io::Result<bool> {
        let track = &record.track;
        crate::storage::write(&stage.join("track.json"), record)?;
        let _disk = self.disk.lock().unwrap();
        if !active() {
            return Err(io::Error::other("Cancelled"));
        }
        let target = self.entry(&track.id);
        let art = track
            .cover
            .as_deref()
            .zip(cover)
            .filter(|(_, bytes)| !bytes.is_empty() && bytes.len() as u64 <= COVER_LIMIT);
        if !importing && let Some((id, bytes)) = art {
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
                if importing || !meta.is_dir() {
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
            fs::rename(stage, &target)?;
        }
        if let Some(index) = self.index.lock().unwrap().as_mut() {
            index.insert(
                track.id.clone(),
                saved.as_ref().unwrap_or(record).entry(&target),
            );
        }
        // Embedded artwork is optional. Cache it after a successful import
        // without replacing an existing shared album cover.
        if importing
            && saved.is_none()
            && let Some((id, bytes)) = art
            && !self.cover(id).exists()
            && let Ok(mut file) = tempfile::NamedTempFile::new_in(&self.dir)
            && file.write_all(bytes).is_ok()
        {
            let _ = file.persist_noclobber(self.cover(id));
        }
        Ok(saved.is_none())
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
    ) -> Result<(), DownloadError> {
        if !active() {
            return Err("Cancelled".into());
        }
        let response = audio_request(stream)?;
        let length = response.content_length();
        if length.is_some_and(|n| n > max) {
            return Err("Prefetch budget exceeded".into());
        }
        let mime = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let input = Cancellable {
            stream: response,
            active: &active,
            remaining: max,
        };
        let input = checked_audio(input, &mime)?;
        self.store_record(record, input, length, cover, &active)
            .map_err(error)?;
        Ok(())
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
        self.download_budget(cache) > 0
    }

    fn download_budget(&self, cache: bool) -> u64 {
        let dir = if cache {
            &self.prefetch.dir
        } else {
            &self.downloads.dir
        };
        #[cfg(unix)]
        if let Some(folder) = dir.ancestors().find(|p| p.exists())
            && let Ok(info) = rustix::fs::statvfs(folder)
        {
            return info
                .f_bavail
                .saturating_mul(info.f_frsize)
                .saturating_sub(128 * 1024 * 1024);
        }
        u64::MAX
    }

    /// Copy an unseekable document once, then inspect and publish it on the
    /// destination volume. The display path never participates in disk access.
    pub fn import_download(
        &self,
        mut file: File,
        size: Option<u64>,
        path: &Path,
        mut hint: Track,
        cancel: &AtomicBool,
    ) -> Result<Option<Track>, String> {
        let active = || !cancel.load(Ordering::Relaxed);
        let saved = |id: &str| self.stores().any(|store| store.lookup(id).is_some());
        if !active() {
            return Err("Cancelled".into());
        }
        if !hint.id.is_empty() && saved(&hint.id) {
            return Ok(None);
        }
        let budget = self.download_budget(false);
        if budget == 0 || size.is_some_and(|n| n > budget) {
            return Err("Storage full".into());
        }
        fs::create_dir_all(&self.downloads.dir).map_err(error)?;
        let stage = tempfile::tempdir_in(&self.downloads.dir).map_err(error)?;
        let payload = stage.path().join("import");
        let mut output = File::create(&payload).map_err(error)?;
        let mut hash = hint.id.is_empty().then(Sha256::new);
        let mut written = 0u64;
        let mut buffer = vec![0; 128 * 1024];
        loop {
            if !active() {
                return Err("Cancelled".into());
            }
            let n = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(error(e)),
            };
            written += n as u64;
            if written > budget {
                return Err("Storage full".into());
            }
            if size.is_some_and(|expected| written > expected) {
                return Err("Incomplete download".into());
            }
            output.write_all(&buffer[..n]).map_err(error)?;
            if let Some(hash) = hash.as_mut() {
                hash.update(&buffer[..n]);
            }
        }
        if written == 0 || size.is_some_and(|expected| written != expected) {
            return Err("Incomplete download".into());
        }
        if let Some(hash) = hash {
            hint.id = format!("rustio-import:{:x}", hash.finalize());
            if saved(&hint.id) {
                return Ok(None);
            }
        }
        if !active() {
            return Err("Cancelled".into());
        }
        // A corrupt third-party tag must not terminate the transfer worker
        // and leave all later files in the batch unprocessed.
        let (format, tagged) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            imported_format(&payload, path, &mut hint)
        }))
        .map_err(|_| "Invalid audio")??;
        if hint.suffix.is_empty() {
            hint.suffix.clone_from(&format);
        }
        // Private paths use offline/<account>/<id>.ext. Neither the account
        // identifier nor the timestamp of an export is an album name.
        let parent = path.parent();
        let path = if parent
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|p| p == "offline")
            || parent
                .and_then(Path::file_name)
                .and_then(|p| p.to_str())
                .is_some_and(|p| p.starts_with("Wavio-Export-"))
        {
            Path::new(path.file_name().unwrap_or_default())
        } else {
            path
        };
        let record = Record {
            track: scan::metadata_with_hint(path, hint, tagged.as_ref()),
            format,
            owner: Owner::User,
            cache_profile: None,
        };
        output.sync_all().map_err(error)?;
        drop(output);
        fs::rename(&payload, stage.path().join(record.filename())).map_err(error)?;
        let cover = tagged.as_ref().and_then(scan::embedded_artwork);
        let added = self
            .downloads
            .publish(stage.path(), &record, cover, active, true)
            .map_err(error)?;
        Ok(added.then_some(record.track))
    }

    pub fn download(
        &self,
        track: Track,
        stream: &Stream,
        cover: Option<&[u8]>,
        owner: Owner,
        format: String,
        active: impl Fn() -> bool,
    ) -> Result<(), DownloadError> {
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
    ) -> Result<(), DownloadError> {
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

    const ICON: &[u8] = include_bytes!("../../../mobile/assets/images/favicon.png");

    #[test]
    fn download_rejects_error_bodies_even_under_audio_headers_without_exposing_server_text() {
        let json = br#"  {"subsonic-response":{"status":"failed","error":{"code":70,"message":"private URL"}}}"#;
        let xml = br#"<?xml version="1.0"?><subsonic-response xmlns="http://subsonic.org/restapi" status="failed"><error code="50" message="private path"/></subsonic-response>"#;
        for (mime, body, kind, code) in [
            (
                "application/json; charset=utf-8",
                json.as_slice(),
                "JSON",
                Some(70),
            ),
            ("audio/mpeg", json.as_slice(), "JSON", Some(70)),
            ("application/octet-stream", xml.as_slice(), "XML", Some(50)),
            (
                "",
                b"\xef\xbb\xbf \r\n<!DOCTYPE html><html>private cookie",
                "HTML",
                None,
            ),
            ("Text/Plain; charset=UTF-8", b"private text", "text", None),
            ("text/plain", b"ID3 tag is corrupt", "text", None),
            ("text/plain", b"MAC address unknown", "text", None),
            ("application/xml", b"\xff\xfe<\0?\0x\0m\0l\0", "XML", None),
            ("application/problem+json", b"{bad", "JSON", None),
        ] {
            assert_eq!(
                checked_audio(body, mime).err(),
                Some(DownloadError::Document { kind, code })
            );
        }
    }

    #[test]
    fn download_replays_the_entire_prefix_and_keeps_cancellation_and_budget_checks() {
        let mut bytes = b"ID3\x04\x00\x00\x00\x00\x00\x00".to_vec();
        bytes.extend((0..18000).map(|i| (i % 251) as u8));
        for (mime, body) in [
            ("text/plain", bytes.clone()),
            ("application/json", flac_metadata(false)),
            ("audio/mpeg; name=notes.xml", b"opaque bytes".to_vec()),
        ] {
            let mut output = Vec::new();
            checked_audio(body.as_slice(), mime)
                .unwrap()
                .read_to_end(&mut output)
                .unwrap();
            assert_eq!(output, body);
        }
        let reader = |active, remaining| Cancellable {
            stream: bytes.as_slice(),
            active: move || active,
            remaining,
        };
        assert_eq!(
            checked_audio(reader(false, 20000), "").err(),
            Some("Cancelled".into())
        );
        assert_eq!(
            checked_audio(reader(true, 128), "").err(),
            Some("Prefetch budget exceeded".into())
        );
        let mut checked = checked_audio(reader(true, 10000), "").unwrap();
        assert!(io::copy(&mut checked, &mut io::sink()).is_err());
    }

    // FLAC metadata blocks only. No samples, playback or external media.
    fn flac_metadata(tagged: bool) -> Vec<u8> {
        let mut bytes = b"fLaC\0\0\0\x22".to_vec();
        let mut info = [0; 34];
        info[..4].copy_from_slice(&[0x10, 0, 0x10, 0]);
        let fields = (44100u64 << 44) | (1 << 41) | (15 << 36) | 88200;
        info[10..18].copy_from_slice(&fields.to_be_bytes());
        bytes.extend(info);
        if !tagged {
            bytes[4] = 0x80;
            return bytes;
        }
        let comments = b"\0\0\0\0\x01\0\0\0\x0c\0\0\0TITLE=Tagged";
        bytes.extend((0x04000000 | comments.len() as u32).to_be_bytes());
        bytes.extend(comments);
        bytes.extend((0x86000000 | (41 + ICON.len() as u32)).to_be_bytes());
        bytes.extend(b"\0\0\0\x03\0\0\0\x09image/png");
        bytes.extend([0; 20]);
        bytes.extend((ICON.len() as u32).to_be_bytes());
        bytes.extend(ICON);
        bytes
    }

    fn document(contents: &[u8]) -> File {
        use std::io::Seek;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(contents).unwrap();
        file.rewind().unwrap();
        file
    }

    #[test]
    fn m4a_opus_and_wma_without_text_tags_use_the_display_name() {
        fn atom(name: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
            let mut out = ((bytes.len() + 8) as u32).to_be_bytes().to_vec();
            out.extend(name);
            out.extend(bytes);
            out
        }
        // Only container descriptions, without any encoded audio samples.
        let mut header = [0; 24];
        header[12..16].copy_from_slice(&48000u32.to_be_bytes());
        header[16..20].copy_from_slice(&96000u32.to_be_bytes());
        let mut media = atom(b"mdhd", &header);
        media.extend(atom(b"hdlr", b"\0\0\0\0\0\0\0\0soun"));
        let mut m4a = atom(b"ftyp", b"M4A \0\0\0\0M4A ");
        m4a.extend(atom(b"moov", &atom(b"trak", &atom(b"mdia", &media))));
        let mut opus = Vec::new();
        for (page, packet) in [
            b"OpusHead\x01\x02\0\0\x80\xbb\0\0\0\0\0".as_slice(),
            b"OpusTags\0\0\0\0\0\0\0\0",
        ]
        .into_iter()
        .enumerate()
        {
            let mut head = [0; 28];
            head[..4].copy_from_slice(b"OggS");
            head[5] = if page == 0 { 2 } else { 4 };
            head[18] = page as u8;
            head[26] = 1;
            head[27] = packet.len() as u8;
            opus.extend(head);
            opus.extend(packet);
        }
        let mut asf = [0u8; 176];
        asf[..16].copy_from_slice(&0x3026b275_8e66_cf11_a6d9_00aa0062ce6cu128.to_be_bytes());
        asf[16] = 126;
        asf[24] = 1;
        asf[30..46].copy_from_slice(&0x9107dcb7_b7a9_cf11_8ee6_00c00c205365u128.to_be_bytes());
        asf[46] = 96;
        asf[54..70].copy_from_slice(&0x409e69f8_4d5b_cf11_a8fd_00805f5c442bu128.to_be_bytes());
        asf[94] = 18;
        asf[110] = 2;
        asf[112..116].copy_from_slice(&48000u32.to_le_bytes());
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path(), "a");
        for (extension, bytes) in [("m4a", m4a), ("opus", opus), ("wma", asf.to_vec())] {
            let path = PathBuf::from(format!("Artist - Name.{extension}"));
            let track = library
                .import_download(
                    document(&bytes),
                    None,
                    &path,
                    Track::default(),
                    &AtomicBool::new(false),
                )
                .unwrap()
                .unwrap();
            assert_eq!(track.suffix, extension);
            assert_eq!(track.title, "Name");
            assert_eq!(track.artist, "Artist");
        }
    }

    #[test]
    fn import_preserves_server_identity_and_embedded_art_without_overwriting() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path(), "account");
        assert!(library.downloads().unwrap().is_empty());
        let cancel = AtomicBool::new(false);
        let bytes = flac_metadata(true);
        let hint = Track {
            id: "server/../1".into(),
            artist: "Server artist".into(),
            album_id: "server album".into(),
            cover: Some("art-key".into()),
            ..Default::default()
        };
        let path = Path::new("Artist - Album - 05 - File.mp3");
        let imported = library
            .import_download(
                document(&bytes),
                Some(bytes.len() as u64),
                path,
                hint.clone(),
                &cancel,
            )
            .unwrap()
            .unwrap();
        assert_eq!(imported.id, hint.id);
        assert_eq!(imported.title, "Tagged");
        assert_eq!(imported.artist, hint.artist);
        assert_eq!(imported.album, "Album");
        assert_eq!(imported.album_id, hint.album_id);
        assert_eq!(imported.track, 5);
        assert_eq!(imported.sample_rate, 44100);
        assert_eq!(imported.duration, 2);
        assert_eq!(imported.suffix, "flac");
        assert_eq!(library.cover("art-key").unwrap(), ICON);
        assert!(
            library
                .stream(&imported)
                .unwrap()
                .url
                .ends_with("/audio.flac")
        );
        assert_eq!(
            library.import_download(
                document(&flac_metadata(false)),
                None,
                path,
                hint.clone(),
                &cancel
            ),
            Ok(None)
        );
        assert_eq!(
            fs::read(library.downloads.path(&hint.id).unwrap()).unwrap(),
            bytes
        );
        let restored = Library::new(root.path(), "account");
        assert_eq!(restored.downloads().unwrap(), vec![imported]);
        assert_eq!(restored.owners().unwrap(), vec![(hint.id, Owner::User)]);
        assert!(
            Library::new(root.path(), "other")
                .downloads()
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn imports_unseekable_documents_and_deduplicates_by_content_across_folders() {
        use std::os::{fd::OwnedFd, unix::net::UnixStream};
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let mut library = Library::new(root.path(), "a");
        let cancel = AtomicBool::new(false);
        let bytes = flac_metadata(false);
        let (reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(&bytes).unwrap();
        drop(writer);
        let imported = library
            .import_download(
                File::from(OwnedFd::from(reader)),
                None,
                Path::new("Band/Album/03. Song.flac"),
                Track::default(),
                &cancel,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            imported.id,
            format!("rustio-import:{:x}", Sha256::digest(&bytes))
        );
        assert_eq!(imported.title, "Song");
        assert_eq!(imported.artist, "Band");
        assert_eq!(imported.track, 3);
        library.configure_folders(
            root.path(),
            &Settings {
                location: Some(other.path().into()),
                ..Default::default()
            },
        );
        assert_eq!(
            library.import_download(
                document(&bytes),
                None,
                Path::new("renamed.flac"),
                Track::default(),
                &cancel
            ),
            Ok(None)
        );
        assert_eq!(library.downloads().unwrap(), vec![imported]);
        assert_eq!(fs::read_dir(&library.downloads.dir).unwrap().count(), 0);
    }

    #[test]
    fn invalid_incomplete_or_cancelled_import_never_publishes_files() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path(), "account");
        let cancel = AtomicBool::new(false);
        let import = |bytes: &[u8], size| {
            library.import_download(
                document(bytes),
                size,
                Path::new("test.mp3"),
                Track::default(),
                &cancel,
            )
        };
        for invalid in [
            b"".as_slice(),
            b"<html>auth error</html>",
            b"plain text",
            b"fLaC",
        ] {
            assert!(import(invalid, None).is_err());
        }
        let bytes = flac_metadata(true);
        assert!(import(&bytes, Some(bytes.len() as u64 + 1)).is_err());
        assert!(import(&bytes, Some(1)).is_err());
        #[cfg(unix)]
        assert_eq!(import(&bytes, Some(u64::MAX)), Err("Storage full".into()));
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(import(&bytes, None), Err("Cancelled".into()));
        assert_eq!(fs::read_dir(&library.downloads.dir).unwrap().count(), 0);
    }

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
