//! Storage preferences are device-wide. Rules, exclusions and pending writes
//! contain server ids and are always saved with their owning account.
use crate::backend::{Client, ItemKind, Playlist, Track};
use crate::catalog::{Catalog, Query};
use crate::storage::Account;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub format: String,
    pub bitrate: u32,
    pub wifi_only: bool,
    pub prefer_stream: bool,
    pub cache: bool,
    pub cache_count: usize,
    pub budget_mb: u64,
    pub cellular: bool,
    pub location: Option<PathBuf>,
    pub folders: Vec<PathBuf>,
    pub auto_sign_out: bool,
    pub http3: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: "raw".into(),
            bitrate: 0,
            wifi_only: false,
            prefer_stream: true,
            cache: true,
            cache_count: 5,
            budget_mb: 500,
            cellular: false,
            location: None,
            folders: Vec::new(),
            auto_sign_out: false,
            http3: false,
        }
    }
}

#[derive(Copy, Clone)]
pub enum CachePolicy<'a> {
    Disabled,
    Offline,
    Quality(&'a str, u32),
}

impl Settings {
    pub fn budget(&self) -> u64 {
        self.budget_mb.clamp(1, 2000) * 1_000_000
    }
    pub fn allow_download(&self, offline: bool) -> bool {
        !offline && (!self.wifi_only || crate::platform::network().wifi())
    }
    pub fn allow_cache(&self) -> bool {
        let n = crate::platform::network();
        self.cache && (n.wifi() || (self.cellular && n.cellular()))
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub cleanup: bool,
    pub songs: bool,
    pub albums: bool,
    pub playlists: bool,
    pub library: bool,
    pub playlist_overrides: BTreeMap<String, bool>,
    pub excluded: BTreeMap<String, String>,
    pub pending: VecDeque<Change>,
    pub queued: VecDeque<Track>,
}

impl Rules {
    pub fn enabled(&self) -> bool {
        self.songs || self.albums || self.playlists || self.library
    }
    pub fn included(&self, p: &Playlist) -> bool {
        self.playlist_overrides
            .get(&p.id)
            .copied()
            .unwrap_or(!p.smart)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Star(ItemKind, String, bool),
    Rate(String, u8),
    Scrobble(String, u64),
    Add(String, String),
    Remove(String, usize, String),
    Delete(String),
}
impl Change {
    pub fn submit(&self, client: &Client) -> Result<(), String> {
        match self {
            Self::Star(kind, id, state) => client.star(*kind, id, *state),
            Self::Rate(id, value) => client.rate(id, *value),
            Self::Scrobble(id, at) => client.scrobble_at(id, true, *at),
            Self::Add(list, id) => client.add_to_playlist(list, std::slice::from_ref(id)),
            Self::Remove(list, i, id) => client.remove_from_playlist(
                list,
                *i,
                &Track {
                    id: id.clone(),
                    ..Default::default()
                },
            ),
            Self::Delete(list) => client.delete_playlist(list),
        }
    }
}

/// A missing owner in a pre-migration download is a manual save. Never release
/// a manual save just because a playlist or favourite changed.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Owner {
    #[default]
    User,
    Rule,
    Library,
}

pub enum Task {
    Save(Box<Track>, Owner),
    Release(String),
    Reassign(String, Owner),
}

#[derive(Default)]
pub struct Transfers {
    pub recheck: bool,
    pub queue_dirty: bool,
    pub plan: VecDeque<Task>,
    pub active: bool,
    pub fetching: bool,
    pub generation: Arc<()>,
    pub next_sync: Option<Instant>,
    pub force: bool,
    pub total: usize,
    pub failure: Option<String>,
    pub retry_track: Option<String>,
    pub cache_key: Option<(Vec<String>, String, u32, u64)>,
    pub cache_generation: Arc<()>,
    pub cache_stats: (usize, u64),
    pub replaying: bool,
    pub next_replay: Option<Instant>,
    pub retry_at: Option<Instant>,
}

impl Transfers {
    pub fn clear_retry(&mut self) {
        self.failure = None;
        self.retry_track = None;
        self.retry_at = None;
    }
}

pub fn own_playlist(p: &Playlist, username: &str) -> bool {
    p.owner.is_empty() || p.owner.eq_ignore_ascii_case(username)
}

fn reconcile(
    saved: Vec<(String, Owner)>,
    mut wanted: HashMap<String, (Track, Owner)>,
) -> VecDeque<Task> {
    let mut tasks = VecDeque::new();
    for (id, owner) in saved {
        let target = wanted.remove(&id);
        if owner == Owner::User {
            continue;
        }
        match target {
            None => tasks.push_back(Task::Release(id)),
            Some((_, new)) if new != owner => tasks.push_back(Task::Reassign(id, new)),
            _ => {}
        }
    }
    tasks.extend(
        wanted
            .into_values()
            .map(|(track, owner)| Task::Save(Box::new(track), owner)),
    );
    tasks
}

/// A failed or incomplete listing must not release any files. Collecting all
/// memberships before calculating the difference also handles overlapping lists.
pub fn plan(
    c: &Catalog,
    account: &Account,
    valid: impl Fn() -> bool,
) -> Result<VecDeque<Task>, String> {
    let rules = &account.offline;
    let mut wanted = HashMap::new();
    let mut include = |track: Track, owner: Owner| {
        if !track.spoken() && !rules.excluded.contains_key(&track.id) {
            wanted.insert(track.id.clone(), (track, owner));
        }
    };
    let check = || {
        if valid() {
            Ok(())
        } else {
            Err("Cancelled".to_owned())
        }
    };
    if rules.library {
        if let Some(client) = &c.client {
            let mut ids = HashSet::new();
            let mut offset = 0;
            loop {
                check()?;
                let page = client.songs(offset, 250)?;
                if page.is_empty() {
                    break;
                }
                let previous = ids.len();
                offset += page.len();
                for track in page {
                    ids.insert(track.id.clone());
                    include(track, Owner::Library);
                }
                if previous == ids.len() {
                    return Err("Server returned a duplicate page".into());
                }
            }
        } else {
            for track in c.tracks.iter() {
                include(track.clone(), Owner::Library);
            }
        }
    }
    if rules.songs || rules.albums {
        check()?;
        let liked = c.load(&Query::Favorites, account, 0)?.music;
        if rules.songs {
            for t in liked.tracks {
                include(t, Owner::Rule);
            }
        }
        if rules.albums {
            for album in liked.albums {
                check()?;
                let tracks = c.load(&Query::Album(album.id), account, 0)?.music.tracks;
                if tracks.len() < album.count {
                    return Err("Incomplete album listing".into());
                }
                for t in tracks {
                    include(t, Owner::Rule);
                }
            }
        }
    }
    if rules.playlists {
        check()?;
        let user = c.client.as_ref().map_or("", Client::username);
        for p in c.load(&Query::Playlists, account, 0)?.playlists {
            if !own_playlist(&p, user) || !rules.included(&p) {
                continue;
            }
            check()?;
            let tracks = c.load(&Query::Playlist(p.id), account, 0)?.music.tracks;
            if tracks.len() < p.count {
                return Err("Incomplete playlist listing".into());
            }
            for t in tracks {
                include(t, Owner::Rule);
            }
        }
    }
    check()?;
    Ok(reconcile(c.files.owners()?, wanted))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_defaults_and_rules_round_trip() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
        let mut r = Rules::default();
        let smart = Playlist {
            id: "x".into(),
            smart: true,
            ..Default::default()
        };
        assert!(!r.included(&smart));
        r.playlist_overrides.insert("x".into(), true);
        assert!(r.included(&smart));
        r.pending.push_back(Change::Rate("z".into(), 4));
        assert!(serde_json::from_slice::<Rules>(&serde_json::to_vec(&r).unwrap()).unwrap() == r);
    }
    #[test]
    fn priority_and_release() {
        use Owner::*;
        let saved = vec![
            ("a".into(), User),
            ("b".into(), Rule),
            ("c".into(), Library),
            ("d".into(), Rule),
        ];
        let wanted = HashMap::from([
            ("b".into(), (Track::default(), Library)),
            ("c".into(), (Track::default(), Rule)),
        ]);
        let mut tasks = reconcile(saved, wanted);
        assert!(matches!(tasks.pop_front(),Some(Task::Reassign(id,Library)) if id=="b"));
        assert!(matches!(tasks.pop_front(),Some(Task::Reassign(id,Rule)) if id=="c"));
        assert!(matches!(tasks.pop_front(),Some(Task::Release(id)) if id=="d"));
        assert!(tasks.is_empty());
    }

    #[test]
    fn offline_rules_combine_library_songs_albums_and_playlist_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let tracks = (0..5)
            .map(|i| Track {
                id: i.to_string(),
                album_id: format!("a{i}"),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        let mut a = Account::default();
        a.set_starred(ItemKind::Track, "0".into(), true, false);
        a.set_starred(ItemKind::Album, "a1".into(), true, false);
        a.playlists.push(crate::storage::LocalPlaylist {
            id: "mine".into(),
            name: "Mine".into(),
            tracks: tracks[1..3].to_vec(),
        });
        a.offline = Rules {
            library: true,
            songs: true,
            albums: true,
            playlists: true,
            ..Default::default()
        };
        a.offline.excluded.insert("4".into(), "Not wanted".into());
        let c = Catalog {
            client: None,
            files: crate::library::Library::new(dir.path(), "scope"),
            tracks: Arc::new(tracks),
            downloads: Default::default(),
        };
        let owners = |account: &Account| {
            plan(&c, account, || true)
                .unwrap()
                .into_iter()
                .map(|t| {
                    let Task::Save(track, owner) = t else {
                        panic!("unrelated deletion")
                    };
                    (track.id, owner)
                })
                .collect::<HashMap<_, _>>()
        };
        let all = owners(&a);
        assert_eq!(all.len(), 4);
        for id in ["0", "1", "2"] {
            assert_eq!(all[id], Owner::Rule);
        }
        assert_eq!(all["3"], Owner::Library);
        a.offline.playlist_overrides.insert("mine".into(), false);
        a.offline.library = false;
        let liked = owners(&a);
        assert_eq!(liked.len(), 2);
        assert_eq!(liked["1"], Owner::Rule);
        assert!(plan(&c, &a, || false).is_err());
    }
}
