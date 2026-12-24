mod downloads;
pub(crate) mod folders;
mod scan;
mod webdav;

use crate::backend::{Album, Artist, Library as Catalog, Track};
pub use downloads::DownloadError;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use webdav::WebDav;

#[derive(Clone, Debug)]
pub struct Library {
    scope: String,
    downloads: Arc<downloads::Downloads>,
    other_folders: Vec<Arc<downloads::Downloads>>,
    prefetch: Arc<downloads::Downloads>,
    tags: Arc<Mutex<scan::TagCache>>,
    collections: Arc<Mutex<Collections>>,
    source: Source,
}

#[derive(Default, Debug)]
struct Collections {
    source: Weak<Vec<Track>>,
    data: Arc<Catalog>,
}

#[derive(Clone, Debug)]
enum Source {
    Server,
    Local(PathBuf),
    WebDav(WebDav),
}

impl Library {
    pub fn new(root: impl AsRef<Path>, scope: &str) -> Self {
        Self {
            scope: scope.into(),
            downloads: Arc::new(downloads::Downloads::new(root.as_ref(), scope)),
            other_folders: Vec::new(),
            prefetch: Arc::new(downloads::Downloads::new(
                &root.as_ref().join("prefetch"),
                scope,
            )),
            tags: Arc::default(),
            collections: Arc::default(),
            source: Source::Server,
        }
    }

    pub fn local(root: impl AsRef<Path>, folder: impl AsRef<Path>) -> Self {
        let path = folder
            .as_ref()
            .canonicalize()
            .unwrap_or_else(|_| folder.as_ref().into());
        let mut library = Self::new(root, &format!("local:{}", path.display()));
        library.source = Source::Local(path);
        library
    }

    pub fn webdav(
        root: impl AsRef<Path>,
        url: &str,
        user: &str,
        password: &str,
    ) -> Result<Self, String> {
        let source = WebDav::new(url, user, password)?;
        let mut library = Self::new(root, &source.scope(user));
        library.source = Source::WebDav(source);
        Ok(library)
    }

    pub fn scope(&self) -> String {
        self.scope.clone()
    }

    // All five album carousels share these summaries. A scan or a download
    // swaps the Arc, invalidating the index without keeping old tracks alive.
    pub fn collections(&self, tracks: &Arc<Vec<Track>>) -> Arc<Catalog> {
        let mut cache = self.collections.lock().unwrap();
        let source = Arc::downgrade(tracks);
        if !cache.source.ptr_eq(&source) {
            cache.data = Arc::new(summaries(tracks, ""));
            cache.source = source;
        }
        cache.data.clone()
    }
}

fn normalized(input: &str) -> String {
    input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn matches(words: &[&str], fields: &[&str]) -> bool {
    if words.is_empty() {
        return true;
    }
    let text = fields.join(" ").to_lowercase();
    words.iter().all(|word| text.contains(word))
}

pub fn search(tracks: &[Track], query: &str) -> Vec<Track> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    tracks
        .iter()
        .filter(|t| matches(&words, &[&t.title, &t.artist, &t.album, &t.genre]))
        .cloned()
        .collect()
}

pub fn catalog(tracks: &[Track], query: &str) -> Catalog {
    let mut result = summaries(tracks, query);
    result.tracks = search(tracks, query);
    result
}

fn summaries(tracks: &[Track], query: &str) -> Catalog {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().collect();
    let mut albums = HashMap::new();
    let mut artists = HashMap::new();
    let mut artist_albums = HashSet::new();
    for track in tracks {
        if !track.album_id.is_empty() {
            let album = albums.entry(&track.album_id).or_insert_with(|| Album {
                id: track.album_id.clone(),
                title: track.album.clone(),
                artist: track.artist.clone(),
                artist_id: track.artist_id.clone(),
                year: track.year,
                ..Default::default()
            });
            album.count += 1;
            album.duration = album.duration.saturating_add(track.duration);
            if album.cover.is_none() {
                album.cover.clone_from(&track.cover);
            }
        }
        if !track.artist_id.is_empty() {
            let artist = artists.entry(&track.artist_id).or_insert_with(|| Artist {
                id: track.artist_id.clone(),
                name: track.artist.clone(),
                ..Default::default()
            });
            if artist.cover.is_none() {
                artist.cover.clone_from(&track.cover);
            }
            if !track.album_id.is_empty()
                && artist_albums.insert((&track.artist_id, &track.album_id))
            {
                artist.count += 1;
            }
        }
    }
    let mut result = Catalog {
        tracks: Vec::new(),
        albums: albums
            .into_values()
            .filter(|a| matches(&words, &[&a.title, &a.artist]))
            .collect(),
        artists: artists
            .into_values()
            .filter(|a| matches(&words, &[&a.name]))
            .collect(),
    };
    result
        .albums
        .sort_by_cached_key(|a| (normalized(&a.title), normalized(&a.artist), a.id.clone()));
    result
        .artists
        .sort_by_cached_key(|a| (normalized(&a.name), a.id.clone()));
    result
}
