use super::{Library, Source, downloads::COVER_LIMIT, normalized};
use crate::backend::Track;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use lofty::{file::TaggedFile, prelude::*};
use std::collections::HashMap;
use std::fmt::Write;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;
use url::Url;

const AUDIO: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "oga", "opus", "wav", "wma", "aiff", "aif", "alac",
];
const IMAGES: &[&str] = &["jpg", "jpeg", "png", "webp", "gif"];
const COVERS: &[&str] = &[
    "cover", "folder", "front", "album", "albumart", "art", "poster", "default",
];

pub(super) struct Entry {
    pub path: PathBuf,
    pub directory: bool,
    pub size: u64,
    pub revision: Option<String>,
}

// Only cache decoded tags. Folder rules and sidecar selection are evaluated on every scan.
pub(super) type TagCache = HashMap<String, (u64, String, Track)>;

#[derive(Default)]
struct Scan {
    previous: TagCache,
    current: TagCache,
    tracks: Vec<Track>,
}

impl Scan {
    fn add(&mut self, source: &Source, entry: Entry, id: String, cover: Option<String>) {
        let cached = self.previous.remove(&id).filter(|(size, revision, _)| {
            entry.size == *size && entry.revision.as_ref() == Some(revision)
        });
        let mut track = if let Some((_, _, track)) = cached {
            track
        } else {
            let file = source.tagged(&entry.path, entry.size);
            let Some(file) = file else {
                // Retry unreadable, unsupported, or temporarily unavailable files next time.
                self.tracks.push(metadata(&entry.path, id, cover, None));
                return;
            };
            metadata(&entry.path, id, None, Some(&file))
        };
        if let Some(revision) = entry.revision {
            self.current
                .insert(track.id.clone(), (entry.size, revision, track.clone()));
        }
        if cover.is_some() {
            track.cover = cover;
        }
        self.tracks.push(track);
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

fn key(prefix: &str, value: &str) -> String {
    let mut key = String::with_capacity(prefix.len() + 2 * value.len());
    key.push_str(prefix);
    for b in value.bytes() {
        let _ = write!(key, "{b:02x}");
    }
    key
}

fn decode(id: &str, prefix: &str) -> Option<String> {
    let hex = id.strip_prefix(prefix)?;
    if !hex.len().is_multiple_of(2) || !hex.is_ascii() {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

impl Source {
    fn id(&self, prefix: &str, path: &Path) -> Option<String> {
        let uri = match self {
            Self::Server => return None,
            Self::Local(root) => Url::from_file_path(root.join(path)).ok()?.to_string(),
            Self::WebDav(_) => format!("webdav:/{}", path.to_str()?),
        };
        Some(key(prefix, &uri))
    }

    pub(super) fn parse_id(&self, id: &str, prefix: &str) -> Option<PathBuf> {
        let uri = decode(id, prefix)?;
        let path = match self {
            Self::Server => return None,
            Self::Local(root) => Url::parse(&uri)
                .ok()?
                .to_file_path()
                .ok()?
                .strip_prefix(root)
                .ok()?
                .to_path_buf(),
            Self::WebDav(_) => PathBuf::from(uri.strip_prefix("webdav:/")?),
        };
        let suffix = extension(&path);
        let allowed = if prefix == "local-track:" {
            AUDIO
        } else {
            IMAGES
        };
        (allowed.contains(&suffix.as_str())
            && path.components().all(|c| matches!(c, Component::Normal(_))))
        .then_some(path)
    }

    fn list(&self, dir: &Path) -> Result<Vec<Entry>, String> {
        let root = match self {
            Self::Server => return Err("Not a file library".into()),
            Self::WebDav(share) => return share.list(dir),
            Self::Local(root) => root,
        };
        let mut entries = Vec::new();
        let directory = root.join(dir);
        let listing = directory.canonicalize().and_then(|path| {
            if !path.starts_with(root) {
                return Err(ErrorKind::PermissionDenied.into());
            }
            fs::read_dir(path)
        });
        let listing = match listing {
            Ok(entries) => entries,
            // Android shared storage may contain restricted folders below a readable root.
            Err(e)
                if !dir.as_os_str().is_empty()
                    && matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) =>
            {
                return Ok(entries);
            }
            Err(e) => return Err(e.to_string()),
        };
        for entry in listing {
            let entry = entry.map_err(|e| e.to_string())?;
            let ty = entry.file_type().map_err(|e| e.to_string())?;
            if !ty.is_file() && !ty.is_dir() {
                continue;
            }
            let metadata = entry.metadata().ok();
            let revision = metadata
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|stamp| stamp.as_nanos().to_string());
            entries.push(Entry {
                path: dir.join(entry.file_name()),
                directory: ty.is_dir(),
                size: metadata.map_or(0, |m| m.len()),
                revision,
            });
        }
        Ok(entries)
    }

    fn read(&self, path: &Path, max: u64) -> Option<Vec<u8>> {
        match self {
            Self::Server => None,
            Self::WebDav(share) => share.read(path, max),
            Self::Local(root) => {
                let file = root.join(path).canonicalize().ok()?;
                if !file.starts_with(root) || !file.is_file() {
                    return None;
                }
                let mut bytes = Vec::new();
                fs::File::open(file)
                    .ok()?
                    .take(max + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                (bytes.len() as u64 <= max).then_some(bytes)
            }
        }
    }

    fn tagged(&self, path: &Path, size: u64) -> Option<TaggedFile> {
        match self {
            Self::Server => None,
            Self::WebDav(share) => share.tagged(path, size),
            Self::Local(root) => {
                let file = root.join(path).canonicalize().ok()?;
                (file.starts_with(root) && file.is_file())
                    .then(|| lofty::read_from_path(file).ok())
                    .flatten()
            }
        }
    }

    pub(super) fn artwork(&self, id: &str) -> Option<Vec<u8>> {
        if let Some(path) = self.parse_id(id, "local-art:") {
            return self.read(&path, COVER_LIMIT);
        }
        let path = self.parse_id(id, "local-track:")?;
        embedded_artwork(&self.tagged(&path, 0)?).map(<[u8]>::to_vec)
    }

    fn walk(&self, dir: &Path, rules: &mut Vec<Gitignore>, scan: &mut Scan) -> Result<(), String> {
        if dir.components().count() > 12 {
            return Ok(());
        }
        let mut entries = self.list(dir)?;
        let file = |name: &str| {
            entries
                .iter()
                .find(|e| !e.directory && e.path.file_name().is_some_and(|s| s == name))
        };
        if file(".nomedia").is_some() {
            return Ok(());
        }
        let previous = rules.len();
        if let Some(entry) = file(".ignore").or_else(|| file(".ndignore")) {
            let Some(bytes) = self.read(&entry.path, 65536) else {
                return Ok(());
            };
            let text = String::from_utf8_lossy(&bytes);
            let patterns = text.trim_start_matches('\u{feff}');
            if patterns.trim().is_empty() {
                return Ok(());
            }
            let mut builder = GitignoreBuilder::new(dir);
            for line in patterns.lines() {
                builder.add_line(None, line).map_err(|e| e.to_string())?;
            }
            rules.push(builder.build().map_err(|e| e.to_string())?);
        }
        entries.retain(|entry| {
            let matched = rules
                .iter()
                .rev()
                .map(|g| g.matched(&entry.path, entry.directory))
                .find(|m| !m.is_none());
            !matched.is_some_and(|m| m.is_ignore())
        });
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let cover = entries
            .iter()
            .filter_map(|entry| {
                if entry.directory
                    || entry.size > COVER_LIMIT
                    || !IMAGES.contains(&extension(&entry.path).as_str())
                {
                    return None;
                }
                let stem = entry.path.file_stem()?.to_str()?.to_ascii_lowercase();
                let split = stem.rsplit_once(['.', '_', '-']).filter(|(_, suffix)| {
                    !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                });
                let name = split.map_or(stem.as_str(), |(name, _)| name);
                let rank = COVERS.iter().position(|&n| n == name)?;
                Some((rank, split.is_some(), &entry.path))
            })
            .min()
            .and_then(|(_, _, path)| self.id("local-art:", path));
        for entry in entries {
            if entry.directory {
                self.walk(&entry.path, rules, scan)?;
            } else if AUDIO.contains(&extension(&entry.path).as_str())
                && let Some(id) = self.id("local-track:", &entry.path)
            {
                scan.add(self, entry, id, cover.clone());
            }
        }
        rules.truncate(previous);
        Ok(())
    }
}

impl Library {
    pub fn scan(&self) -> Result<Vec<Track>, String> {
        let mut tags = self.tags.lock().unwrap();
        let mut scan = Scan {
            previous: std::mem::take(&mut *tags),
            ..Default::default()
        };
        self.source
            .walk(Path::new(""), &mut Vec::new(), &mut scan)?;
        *tags = scan.current;
        Ok(scan.tracks)
    }

    pub fn lyrics(&self, track: &Track) -> Option<String> {
        let path = self.source.parse_id(&track.id, "local-track:")?;
        if let Ok(files) = self.source.list(path.parent()?) {
            let stem = path.file_stem()?.to_str()?.to_lowercase();
            let name = path.file_name()?.to_str()?.to_lowercase();
            for ext in ["ttml", "elrc", "lrc", "txt"] {
                for candidate in [format!("{stem}.{ext}"), format!("{name}.{ext}")] {
                    if let Some(entry) = files.iter().find(|e| {
                        !e.directory
                            && e.path
                                .file_name()
                                .is_some_and(|n| n.to_string_lossy().to_lowercase() == candidate)
                    }) && let Some(bytes) = self.source.read(&entry.path, 1024 * 1024)
                    {
                        let text = lyrics_text(&bytes);
                        if ext != "ttml" || !crate::lyrics::parse(&text).is_empty() {
                            return Some(text);
                        }
                    }
                }
            }
        }
        self.source
            .tagged(&path, 0)?
            .tags()
            .iter()
            .find_map(|tag| tag.get_string(&ItemKey::Lyrics).map(str::to_owned))
    }
}

fn lyrics_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[255, 254]) || bytes.starts_with(&[254, 255]) {
        let units: Vec<_> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&word| {
                if bytes[0] == 255 {
                    u16::from_le_bytes(word)
                } else {
                    u16::from_be_bytes(word)
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes)
        .trim_start_matches('\u{feff}')
        .to_owned()
}

fn folder(path: Option<&Path>) -> &str {
    path.and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .trim()
}

fn meaningful(name: &str) -> bool {
    !name.bytes().all(|b| b.is_ascii_digit())
        && !matches!(
            name.to_lowercase().as_str(),
            "music"
                | "musique"
                | "musik"
                | "download"
                | "downloads"
                | "media"
                | "audio"
                | "sound"
                | "sounds"
                | "song"
                | "songs"
                | "track"
                | "tracks"
                | "mp3"
                | "mp3s"
                | "flac"
                | "telegram"
                | "whatsapp"
                | "whatsapp audio"
                | "bluetooth"
                | "received"
                | "sdcard"
                | "sd card"
                | "storage"
                | "emulated"
                | "primary"
                | "documents"
                | "document"
                | "dcim"
                | "android"
                | "data"
                | "files"
                | "new folder"
                | "misc"
                | "temp"
                | "tmp"
        )
}

pub(super) fn embedded_artwork(file: &TaggedFile) -> Option<&[u8]> {
    file.tags()
        .iter()
        .flat_map(|tag| tag.pictures())
        .map(|picture| picture.data())
        .find(|data| !data.is_empty() && data.len() as u64 <= COVER_LIMIT)
}

fn metadata(path: &Path, id: String, sidecar: Option<String>, file: Option<&TaggedFile>) -> Track {
    metadata_with_hint(
        path,
        Track {
            id,
            cover: sidecar,
            ..Default::default()
        },
        file,
    )
}

// A server record can preserve details lost during transcoding. Fill gaps
// from the actual file before deriving names and local collection IDs.
pub(super) fn metadata_with_hint(
    path: &Path,
    mut track: Track,
    file: Option<&TaggedFile>,
) -> Track {
    if track.suffix.is_empty() {
        track.suffix = extension(path);
    }
    let mut album_artist = String::new();
    if let Some(file) = file {
        let properties = file.properties();
        if track.duration == 0 {
            track.duration = properties.duration().as_secs();
        }
        if track.sample_rate == 0 {
            track.sample_rate = properties.sample_rate().unwrap_or_default();
        }
        if track.bitrate == 0 {
            track.bitrate = properties
                .audio_bitrate()
                .or(properties.overall_bitrate())
                .unwrap_or_default();
        }
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            if track.replay_gain.empty() {
                track.replay_gain = crate::sound::ReplayGain::tags(tag);
            }
            for (field, value) in [
                (&mut track.title, tag.title()),
                (&mut track.artist, tag.artist()),
                (&mut track.album, tag.album()),
                (&mut track.genre, tag.genre()),
            ] {
                if field.trim().is_empty() {
                    *field = value.unwrap_or_default().trim().to_owned();
                }
            }
            if track.track == 0 {
                track.track = tag.track().unwrap_or_default();
            }
            if track.year == 0 {
                track.year = tag.year().unwrap_or_default();
            }
            album_artist = tag
                .get_string(&ItemKey::AlbumArtist)
                .unwrap_or_default()
                .trim()
                .to_owned();
        }
        if track.cover.is_none() && embedded_artwork(file).is_some() {
            track.cover = Some(track.id.clone());
        }
    }
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut number = None;
    let mut parts = Vec::new();
    for part in stem.split(" - ").map(str::trim).filter(|s| !s.is_empty()) {
        if number.is_none()
            && part.len() <= 3
            && let Ok(n) = part.parse::<u32>()
        {
            number = Some(n);
        } else {
            parts.push(part);
        }
    }
    let mut title = parts.last().copied().unwrap_or(&stem);
    if parts.len() <= 1 {
        let digits = title.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=3).contains(&digits) {
            let rest = title[digits..].trim_start_matches(['-', '.', '_', ')', ']']);
            if rest.starts_with(char::is_whitespace) && !rest.trim().is_empty() {
                number = number.or_else(|| title[..digits].parse().ok());
                title = rest.trim();
            }
        }
    }
    if track.title.is_empty() {
        track.title = title.into();
    }
    if track.track == 0 {
        track.track = number.unwrap_or_default();
    }
    let parent = folder(path.parent());
    let grandparent = folder(path.parent().and_then(Path::parent));
    if track.artist.is_empty() {
        if parts.len() >= 2 {
            track.artist = parts[0].into();
        } else if meaningful(grandparent) {
            track.artist = grandparent.into();
        }
    }
    if track.album.is_empty() {
        if parts.len() >= 3 {
            track.album = parts[parts.len() - 2].into();
        } else if meaningful(parent) || track.artist.is_empty() {
            track.album = parent.into();
        }
    }
    if album_artist.is_empty() {
        album_artist.clone_from(&track.artist);
    }
    if track.album_id.is_empty() {
        track.album_id = key(
            "local-album:",
            &format!("{} {}", normalized(&track.album), normalized(&album_artist)),
        );
    }
    if track.artist_id.is_empty() {
        track.artist_id = key("local-artist:", &normalized(&track.artist));
    }
    track
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::catalog;

    #[test]
    fn folder_scan_keeps_stable_ids_and_picks_art_and_lyrics() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Music/Группа/Альбом");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("03. Трек #1.MP3");
        fs::write(&file, b"").unwrap();
        fs::write(dir.join("03. Трек #1.lrc"), "[00:02]A").unwrap();
        fs::write(dir.join("front.png"), b"front").unwrap();
        fs::write(dir.join("Cover.JPG"), b"cover").unwrap();
        fs::write(dir.join("cover.1.jpg"), b"other").unwrap();
        fs::write(dir.join("04 - B.flac"), b"").unwrap();
        let library = Library::local(root.path(), root.path().join("Music"));
        let tracks = library.scan().unwrap();
        assert_eq!(tracks.len(), 2);
        let first = &tracks[0];
        assert_eq!(first.title, "Трек #1");
        assert_eq!(first.artist, "Группа");
        assert_eq!(first.album, "Альбом");
        assert_eq!(first.track, 3);
        assert_eq!(first.suffix, "mp3");
        assert_eq!(
            library.cover(first.cover.as_ref().unwrap()).unwrap(),
            b"cover"
        );
        assert_eq!(library.lyrics(first).as_deref(), Some("[00:02]A"));
        let stream = library.stream(first).unwrap();
        assert_eq!(
            Url::parse(&stream.url).unwrap().to_file_path().unwrap(),
            file.canonicalize().unwrap()
        );
        assert_eq!(decode(&first.id, "local-track:").unwrap(), stream.url);
        let results = catalog(&tracks, "гРуППА альбом");
        assert_eq!(results.albums.len(), 1);
        assert_eq!(results.albums[0].count, 2);
        assert_eq!(results.tracks[0].album_id, results.albums[0].id);
        assert_eq!(catalog(&tracks, "").artists[0].count, 1);
        assert_eq!(catalog(&tracks, "ТРЕК").tracks.len(), 1);
        assert!(Library::new(root.path(), "server").stream(first).is_none());
        assert!(
            Library::local(root.path(), root.path().join("another"))
                .stream(first)
                .is_none()
        );
    }

    #[test]
    fn directory_rules_cascade_and_do_not_leak_into_sibling_folders() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path();
        for dir in ["A", "B", "C", "D", "E"] {
            fs::create_dir_all(folder.join(dir)).unwrap();
            fs::write(folder.join(dir).join("song.mp3"), b"").unwrap();
            fs::write(folder.join(dir).join("song.wav"), b"").unwrap();
        }
        fs::write(folder.join(".ignore"), "*.wav").unwrap();
        fs::write(folder.join("A/.ignore"), "!song.wav").unwrap();
        fs::write(folder.join("B/.nomedia"), "anything").unwrap();
        fs::write(folder.join("C/.ndignore"), " ").unwrap();
        fs::write(folder.join("D/.ndignore"), "song.mp3").unwrap();
        let library = Library::local(root.path(), folder);
        let tracks = library.scan().unwrap();
        assert_eq!(
            tracks.iter().map(|t| t.album.as_str()).collect::<Vec<_>>(),
            ["A", "A", "E"]
        );
    }

    #[test]
    fn rescanning_reuses_only_unchanged_tags_and_always_reconsiders_sidecars() {
        let root = tempfile::tempdir().unwrap();
        let song = root.path().join("song.mp3");
        fs::write(&song, []).unwrap();
        let library = Library::local(root.path(), root.path());
        let entry = library.source.list(Path::new("")).unwrap().pop().unwrap();
        let id = library.source.id("local-track:", &entry.path).unwrap();
        let cached = Track {
            id: id.clone(),
            title: "From tags".into(),
            cover: Some(id.clone()),
            ..Default::default()
        };
        library
            .tags
            .lock()
            .unwrap()
            .insert(id.clone(), (entry.size, entry.revision.unwrap(), cached));
        fs::write(root.path().join("cover.png"), b"art").unwrap();
        let tracks = library.scan().unwrap();
        assert_eq!(tracks[0].title, "From tags");
        assert_ne!(tracks[0].cover.as_ref(), Some(&id));
        fs::remove_file(root.path().join("cover.png")).unwrap();
        assert_eq!(library.scan().unwrap()[0].cover.as_ref(), Some(&id));
        fs::write(song, b"changed").unwrap();
        assert_eq!(library.scan().unwrap()[0].title, "song");
        assert!(library.tags.lock().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_folder_cannot_expose_another_library() {
        let root = tempfile::tempdir().unwrap();
        let music = root.path().join("music");
        let moved = root.path().join("moved");
        fs::create_dir_all(music.join("album")).unwrap();
        fs::write(music.join("album/song.mp3"), []).unwrap();
        let library = Library::local(root.path(), &music);
        let song = library.scan().unwrap().pop().unwrap();
        fs::rename(music.join("album"), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, music.join("album")).unwrap();
        assert!(library.stream(&song).is_none());
        assert!(library.source.list(Path::new("album")).unwrap().is_empty());
        assert!(library.scan().unwrap().is_empty());
        fs::rename(&music, root.path().join("old")).unwrap();
        std::os::unix::fs::symlink(&moved, &music).unwrap();
        assert!(library.scan().is_err());
    }

    #[test]
    fn file_names_and_utf16_sidecars() {
        let track = metadata(
            Path::new("Artist - Album - 05 - Track.flac"),
            "id".into(),
            None,
            None,
        );
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.album, "Album");
        assert_eq!(track.track, 5);
        assert_eq!(track.title, "Track");
        assert_eq!(lyrics_text(&[255, 254, 0x10, 0x04]), "А");
        assert_eq!(lyrics_text(&[254, 255, 0x04, 0x10]), "А");
        assert_eq!(lyrics_text(b"\xef\xbb\xbfA"), "A");
    }
}
