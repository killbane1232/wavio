use crate::backend::{Client, ItemKind, ServerType, Station, Track};
use crate::queue::Queue;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Navidrome,
    OpenSubsonic,
    Jellyfin,
    Local,
    WebDav,
}

impl Source {
    pub fn server_type(&self) -> Option<ServerType> {
        match self {
            Self::Navidrome => Some(ServerType::Navidrome),
            Self::OpenSubsonic => Some(ServerType::OpenSubsonic),
            Self::Jellyfin => Some(ServerType::Jellyfin),
            _ => None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub source: Source,
    pub address: String,
    pub user: String,
}

impl Profile {
    pub fn label(&self) -> String {
        if self.user.is_empty() {
            self.address.clone()
        } else {
            format!("{} · {}", self.user, self.address)
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Session {
    Server(Client),
    Local(PathBuf),
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub updates: crate::updates::Preferences,
    pub appearance: crate::appearance::Appearance,
    pub downloads: crate::offline::Settings,
    pub sound: crate::sound::Sound,
    pub player: crate::player::Preferences,
    pub language: String,
    pub profiles: Vec<Profile>,
    pub create_tab: bool,
    pub show_quality: bool,
    pub scrobble: bool,
    pub hidden: HashSet<String>,
    pub order: Vec<String>,
    pub track_sort: String,
    pub radio: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            appearance: Default::default(),
            updates: Default::default(),
            downloads: Default::default(),
            sound: Default::default(),
            player: Default::default(),
            language: String::new(),
            profiles: Vec::new(),
            create_tab: true,
            show_quality: true,
            scrobble: true,
            hidden: HashSet::new(),
            order: Vec::new(),
            track_sort: String::new(),
            radio: true,
        }
    }
}

pub fn local_playlist_id() -> String {
    format!("local:{:032x}", rand::random::<u128>())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LocalPlaylist {
    #[serde(default = "local_playlist_id")]
    pub id: String,
    pub name: String,
    pub tracks: Vec<Track>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Account {
    pub offline: crate::offline::Rules,
    pub queue_ledger: crate::sound::Ledger,
    pub shortcuts: Vec<crate::appearance::Shortcut>,
    pub bookmarks: Vec<crate::backend::Bookmark>,
    pub podcast_progress: HashMap<String, u64>,
    pub ratings: HashMap<String, u8>,
    pub feeds: Vec<crate::backend::Podcast>,
    pub subscriptions: Vec<crate::backend::Podcast>,
    pub streams: HashMap<String, String>,
    pub taddy_user: String,
    pub taddy_key: String,
    pub queue: Queue,
    pub history: Vec<Track>,
    pub searches: Vec<String>,
    pub likes: HashMap<ItemKind, HashSet<String>>,
    // Until the first complete server listing, downloaded tracks may carry the
    // only known favorite flag. Remember explicit removals across restarts.
    pub favorites_synced: bool,
    pub removed_favorites: HashMap<ItemKind, HashSet<String>>,
    pub playlists: Vec<LocalPlaylist>,
    pub stations: Vec<Station>,
    pub play_count: HashMap<String, u64>,
}

impl Account {
    pub fn for_query(&self, q: &crate::catalog::Query) -> Self {
        use crate::catalog::Query;
        let mut snapshot = Self::default();
        match q {
            Query::Episodes(..) | Query::Taddy(_) | Query::Podcasts => {
                snapshot.feeds = self.feeds.clone();
                snapshot.taddy_user = self.taddy_user.clone();
                snapshot.taddy_key = self.taddy_key.clone();
                return snapshot;
            }
            Query::Stations => snapshot.stations = self.stations.clone(),
            Query::History | Query::Albums(crate::backend::AlbumOrder::Recent) => {
                snapshot.history = self.history.clone()
            }
            Query::Albums(crate::backend::AlbumOrder::Frequent) => {
                snapshot.play_count = self.play_count.clone()
            }
            Query::Playlists | Query::Playlist(_) => snapshot.playlists = self.playlists.clone(),
            _ => {}
        }
        snapshot.likes = self.likes.clone();
        snapshot.favorites_synced = self.favorites_synced;
        snapshot.removed_favorites = self.removed_favorites.clone();
        snapshot.ratings = self.ratings.clone();
        snapshot
    }
    pub fn starred(&self, kind: ItemKind, id: &str) -> bool {
        self.likes.get(&kind).is_some_and(|s| s.contains(id))
    }

    pub fn cached_starred(&self, kind: ItemKind, id: &str, initial: bool) -> bool {
        self.starred(kind, id)
            || (initial
                && !self.favorites_synced
                && !self
                    .removed_favorites
                    .get(&kind)
                    .is_some_and(|s| s.contains(id)))
    }

    pub fn set_starred(&mut self, kind: ItemKind, id: String, value: bool, remote: bool) {
        let likes = self.likes.entry(kind).or_default();
        if value {
            if let Some(removed) = self.removed_favorites.get_mut(&kind) {
                removed.remove(&id);
            }
            likes.insert(id);
        } else {
            likes.remove(&id);
            if remote && !self.favorites_synced {
                self.removed_favorites.entry(kind).or_default().insert(id);
            }
        }
    }

    pub fn sync_favorites(&mut self, music: &crate::backend::Library) -> bool {
        let likes = HashMap::from([
            (
                ItemKind::Track,
                music.tracks.iter().map(|t| t.id.clone()).collect(),
            ),
            (
                ItemKind::Album,
                music.albums.iter().map(|a| a.id.clone()).collect(),
            ),
            (
                ItemKind::Artist,
                music.artists.iter().map(|a| a.id.clone()).collect(),
            ),
        ]);
        if self.favorites_synced && self.likes == likes {
            return false;
        }
        self.favorites_synced = true;
        self.removed_favorites.clear();
        self.likes = likes;
        true
    }

    pub fn record(&mut self, track: Track) {
        self.history.retain(|t| t.id != track.id);
        self.history.truncate(99);
        *self.play_count.entry(track.id.clone()).or_default() += 1;
        self.history.insert(0, track);
    }
}

pub fn account_path(root: &Path, scope: &str) -> PathBuf {
    root.join(format!(
        "account-{:x}.json",
        Sha256::digest(scope.as_bytes())
    ))
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_reader(BufReader::new(std::fs::File::open(path).ok()?)).ok()
}

pub fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let mut out = BufWriter::new(tmp.as_file_mut());
    serde_json::to_writer(&mut out, value)?;
    out.flush()?;
    drop(out);
    tmp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_data_remains_scoped_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let alice = account_path(root.path(), "https://host/../alice");
        let bob = account_path(root.path(), "https://host/../bob");
        let mut a = Account::default();
        a.likes
            .entry(ItemKind::Track)
            .or_default()
            .insert("1".into());
        a.queue.play(
            vec![Track {
                id: "1".into(),
                ..Default::default()
            }],
            0,
        );
        write(&alice, &a).unwrap();
        assert_eq!(alice.parent(), Some(root.path()));
        let saved = read::<Account>(&alice).unwrap();
        assert!(saved.starred(ItemKind::Track, "1"));
        assert_eq!(saved.queue.current().unwrap().id, "1");
        assert!(read::<Account>(&bob).is_none());
    }
}
