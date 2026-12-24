use crate::backend::{AlbumOrder, Client, Genre, ItemKind, Library, Playlist, Station, Track};
use crate::{library, storage::Account};
use rand::seq::SliceRandom;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

pub const PAGE: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Query {
    Similar(String),
    Albums(AlbumOrder),
    Album(String),
    Artists,
    Artist(String),
    Playlists,
    PlaylistFolder(String),
    Audiobooks,
    Playlist(String),
    Tracks,
    SearchTracks(String),
    SortedTracks(String),
    Favorites,
    Search(String),
    Genres,
    Genre(String),
    Random,
    Stations,
    Radio(String),
    TopRadio,
    Podcasts,
    Taddy(String),
    Episodes(String, bool),
    Downloads,
    History,
}

#[derive(Default, Clone)]
pub struct Listing {
    pub music: Library,
    pub playlists: Vec<Playlist>,
    pub genres: Vec<Genre>,
    pub stations: Vec<Station>,
    pub podcasts: Vec<crate::backend::Podcast>,
    pub streams: Vec<(String, String)>,
    pub more: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum GenreOrder {
    #[default]
    Name,
    Songs,
    Albums,
}

impl GenreOrder {
    fn count(self, genre: &Genre) -> Option<u64> {
        match self {
            Self::Name => None,
            Self::Songs => genre.songs,
            Self::Albums => genre.albums,
        }
        .filter(|&n| n > 0)
    }

    pub fn available(self, genres: &[Genre]) -> bool {
        self == Self::Name || genres.iter().any(|g| self.count(g).is_some())
    }

    pub fn sorted(self, genres: &[Genre], descending: bool) -> Vec<&Genre> {
        let mut entries: Vec<_> = genres.iter().collect();
        if self == Self::Name {
            entries.sort_by_cached_key(|g| g.name.to_lowercase());
            if descending {
                entries.reverse();
            }
        } else {
            // Unreported counts stay at the end in both directions.
            entries.sort_by_key(|g| match self.count(g) {
                Some(n) if descending => u64::MAX - n,
                Some(n) => n,
                None => u64::MAX,
            });
        }
        entries
    }
}

fn local_genres(tracks: &[Track]) -> Vec<Genre> {
    let mut groups = BTreeMap::new();
    for track in tracks.iter().filter(|t| !t.genre.trim().is_empty()) {
        let (songs, albums) = groups
            .entry(track.genre.as_str())
            .or_insert_with(|| (0, HashSet::new()));
        *songs += 1;
        if !track.album_id.is_empty() {
            albums.insert(track.album_id.as_str());
        }
    }
    groups
        .into_iter()
        .map(|(name, (songs, albums))| Genre {
            name: name.into(),
            songs: Some(songs),
            albums: Some(albums.len() as u64),
        })
        .collect()
}

impl Listing {
    pub fn len(&self) -> usize {
        self.music.tracks.len()
            + self.music.albums.len()
            + self.music.artists.len()
            + self.playlists.len()
            + self.genres.len()
            + self.stations.len()
            + self.podcasts.len()
    }
    pub fn extend(&mut self, mut other: Listing) {
        self.music.tracks.append(&mut other.music.tracks);
        self.music.albums.append(&mut other.music.albums);
        self.more = other.more;
    }
}

#[derive(Clone)]
pub struct Catalog {
    pub client: Option<Client>,
    pub files: library::Library,
    pub tracks: Arc<Vec<Track>>,
    pub downloads: Arc<Vec<Track>>,
}

impl Catalog {
    pub fn offline_listing(&self, q: &Query, account: &Account) -> Result<Listing, String> {
        let mut offline = self.clone();
        offline.tracks = offline.downloads.clone();
        offline.client = None;
        let mut data = offline.load_inner(q, account, 0, true)?;
        if matches!(q, Query::History) {
            let saved: HashSet<_> = self.downloads.iter().map(|t| t.id.as_str()).collect();
            data.music.tracks.retain(|t| saved.contains(t.id.as_str()));
        }
        Ok(data)
    }

    pub fn load(&self, q: &Query, account: &Account, offset: usize) -> Result<Listing, String> {
        self.load_inner(q, account, offset, false)
    }

    fn load_inner(
        &self,
        q: &Query,
        account: &Account,
        offset: usize,
        from_downloads: bool,
    ) -> Result<Listing, String> {
        let mut data = Listing::default();
        let music = &mut data.music;
        match q {
            Query::PlaylistFolder(_) => {
                return self.load_inner(&Query::Playlists, account, 0, from_downloads);
            }
            Query::Audiobooks => {
                if let Some(client) = &self.client {
                    music.tracks = client.audiobooks(offset, PAGE)?;
                    data.more = music.tracks.len() == PAGE;
                }
                return Ok(data);
            }
            Query::TopRadio => {
                data.stations = crate::backend::radio_top(offset, 25)?;
                return Ok(data);
            }
            Query::Radio(text) => {
                data.stations = crate::backend::radio_search(text, offset, 100)?;
                return Ok(data);
            }
            Query::Taddy(text) => {
                data.podcasts =
                    crate::backend::taddy_search(&account.taddy_user, &account.taddy_key, text)?;
                return Ok(data);
            }
            Query::Podcasts => {
                data.podcasts = account.feeds.clone();
                if let Some(client) = &self.client
                    && client.kind() == crate::backend::ServerType::OpenSubsonic
                {
                    data.podcasts.extend(client.podcasts()?);
                }
                return Ok(data);
            }
            Query::Episodes(id, taddy) => {
                let rss = account.feeds.iter().any(|f| f.id == *id);
                let episodes = if *taddy {
                    crate::backend::taddy_episodes(&account.taddy_user, &account.taddy_key, id)?
                } else if rss {
                    crate::backend::feed_episodes(id)?
                } else if let Some(client) = &self.client {
                    client.episodes(id)?
                } else {
                    Vec::new()
                };
                for mut episode in episodes {
                    episode.track.podcast = true;
                    if (*taddy || rss)
                        && let Some(id) = &mut episode.track.cover
                    {
                        id.insert_str(0, "taddy-cover:");
                    }
                    if let Some(url) = episode.url {
                        data.streams.push((episode.track.id.clone(), url));
                    }
                    music.tracks.push(episode.track);
                }
                return Ok(data);
            }
            _ => {}
        }
        if matches!(q, Query::Downloads | Query::History) {
            music.tracks = if *q == Query::Downloads {
                self.downloads.as_ref().clone()
            } else {
                account.history.clone()
            };
            for track in &mut music.tracks {
                let initial = (from_downloads || self.client.is_some()) && track.starred;
                track.starred = account.cached_starred(ItemKind::Track, &track.id, initial);
            }
            return Ok(data);
        }
        if *q == Query::Stations {
            data.stations = account.stations.clone();
            if let Some(client) = &self.client {
                data.stations.extend(client.stations()?);
            }
            return Ok(data);
        }
        let Some(client) = &self.client else {
            return self.local(q, account, from_downloads);
        };
        match q {
            Query::Albums(order) => music.albums = client.albums(*order, offset, PAGE)?,
            Query::Album(id) => music.tracks = client.album(id)?,
            Query::Similar(id) => music.tracks = client.similar(id)?,
            Query::Artists => music.artists = client.artists()?,
            Query::Artist(id) => music.albums = client.artist(id)?,
            Query::Playlists => data.playlists = client.playlists()?,
            Query::Playlist(id) => music.tracks = client.playlist(id)?,
            Query::Tracks => music.tracks = client.songs(offset, PAGE)?,
            Query::SearchTracks(text) => {
                music.tracks = client.track_page(text, "", offset, PAGE)?
            }
            Query::SortedTracks(sort) => {
                music.tracks = client.track_page("", sort, offset, PAGE)?
            }
            Query::Favorites => *music = client.favorites()?,
            Query::Search(text) => *music = client.search(text)?,
            Query::Genres => data.genres = client.genres()?,
            Query::Genre(name) => music.tracks = client.genre(name, offset, PAGE)?,
            Query::Random => music.tracks = client.random_songs(50)?,
            _ => unreachable!(),
        }
        data.more = data.len() == PAGE
            && matches!(q,Query::Albums(order) if *order!=AlbumOrder::Random)
            || music_page(q, data.music.tracks.len());
        Ok(data)
    }

    fn local(&self, q: &Query, account: &Account, from_downloads: bool) -> Result<Listing, String> {
        let mut data = Listing::default();
        let music = &mut data.music;
        let tracks = &self.tracks;
        let liked =
            |t: &Track| account.cached_starred(ItemKind::Track, &t.id, from_downloads && t.starred);
        match q {
            Query::Search(text) => *music = library::catalog(tracks, text),
            Query::Albums(_) | Query::Artist(_) | Query::Artists | Query::Favorites => {
                let collections = self.files.collections(tracks);
                match q {
                    Query::Albums(order) => {
                        music.albums.clone_from(&collections.albums);
                        match order {
                            AlbumOrder::Random => music.albums.shuffle(&mut rand::thread_rng()),
                            AlbumOrder::Recent => {
                                let recent: HashSet<_> = account
                                    .history
                                    .iter()
                                    .map(|t| t.album_id.as_str())
                                    .collect();
                                music.albums.retain(|a| recent.contains(a.id.as_str()));
                                music.albums.sort_by_key(|a| {
                                    account.history.iter().position(|t| t.album_id == a.id)
                                });
                            }
                            AlbumOrder::Frequent => {
                                let mut counts = BTreeMap::new();
                                for t in tracks.iter() {
                                    *counts.entry(&t.album_id).or_insert(0u64) +=
                                        account.play_count.get(&t.id).copied().unwrap_or(0);
                                }
                                music
                                    .albums
                                    .retain(|a| counts.get(&a.id).is_some_and(|&n| n > 0));
                                music
                                    .albums
                                    .sort_by_key(|a| std::cmp::Reverse(counts.get(&a.id).copied()));
                            }
                            AlbumOrder::Newest => music.albums.reverse(),
                            AlbumOrder::Starred => music
                                .albums
                                .retain(|a| account.starred(ItemKind::Album, &a.id)),
                            AlbumOrder::Alphabetical => {}
                        }
                    }
                    Query::Artist(id) => {
                        music.albums = collections
                            .albums
                            .iter()
                            .filter(|a| a.artist_id == *id)
                            .cloned()
                            .collect();
                        music.tracks = tracks
                            .iter()
                            .filter(|t| t.artist_id == *id)
                            .cloned()
                            .collect();
                    }
                    Query::Artists => {
                        music.artists.clone_from(&collections.artists);
                    }
                    Query::Favorites => {
                        music.tracks = tracks.iter().filter(|t| liked(t)).cloned().collect();
                        music.albums = collections
                            .albums
                            .iter()
                            .filter(|a| account.starred(ItemKind::Album, &a.id))
                            .cloned()
                            .collect();
                        music.artists = collections
                            .artists
                            .iter()
                            .filter(|a| account.starred(ItemKind::Artist, &a.id))
                            .cloned()
                            .collect();
                    }
                    _ => {}
                }
            }
            Query::Album(id) => {
                music.tracks = tracks
                    .iter()
                    .filter(|t| t.album_id == *id)
                    .cloned()
                    .collect();
                music.tracks.sort_by_key(|t| t.track);
            }
            Query::Genre(name) => {
                music.tracks = tracks
                    .iter()
                    .filter(|t| t.genre == *name)
                    .cloned()
                    .collect()
            }
            Query::Genres => data.genres = local_genres(tracks),
            Query::Tracks | Query::SortedTracks(_) => music.tracks = tracks.as_ref().clone(),
            Query::SearchTracks(text) => music.tracks = library::search(tracks, text),
            Query::Random => {
                music.tracks = tracks
                    .choose_multiple(&mut rand::thread_rng(), 50)
                    .cloned()
                    .collect()
            }
            Query::Playlists => {
                data.playlists = account
                    .playlists
                    .iter()
                    .map(|p| Playlist {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        count: p.tracks.len(),
                        cover: p.tracks.first().and_then(|t| t.cover.clone()),
                        duration: p
                            .tracks
                            .iter()
                            .fold(0u64, |sum, t| sum.saturating_add(t.duration)),
                        ..Default::default()
                    })
                    .collect()
            }
            Query::Playlist(id) => {
                if let Some(p) = account.playlists.iter().find(|p| p.id == *id) {
                    music.tracks = p.tracks.clone();
                }
            }
            _ => {}
        }
        for t in &mut music.tracks {
            t.starred = liked(t);
            if let Some(rating) = account.ratings.get(&t.id) {
                t.rating = *rating;
            }
        }
        for a in &mut music.albums {
            a.starred = account.starred(ItemKind::Album, &a.id);
        }
        for a in &mut music.artists {
            a.starred = account.starred(ItemKind::Artist, &a.id);
        }
        Ok(data)
    }
}

fn music_page(q: &Query, len: usize) -> bool {
    // Some servers impose their own page size. Continue at the number of
    // received tracks until the library browse returns an empty page.
    match q {
        Query::Tracks | Query::SortedTracks(_) | Query::SearchTracks(_) => len != 0,
        Query::Genre(_) => len == PAGE,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_counts_group_distinct_albums_within_each_genre() {
        let track = |genre: &str, album: &str| Track {
            genre: genre.into(),
            album_id: album.into(),
            ..Default::default()
        };
        let genres = local_genres(&[
            track("Blues", "a"),
            track("Blues", "a"),
            track("Blues", "b"),
            track("Jazz", "a"),
            track("", "b"),
        ]);
        assert_eq!(genres.len(), 2);
        assert_eq!((genres[0].songs, genres[0].albums), (Some(3), Some(2)));
        assert_eq!((genres[1].songs, genres[1].albums), (Some(1), Some(1)));
    }

    #[test]
    fn genre_order_places_unknown_counts_last_in_both_directions() {
        let genre = |name: &str, songs| Genre {
            name: name.into(),
            songs,
            albums: Some(0),
        };
        let genres = [
            genre("Rock", None),
            genre("jazz", Some(3)),
            genre("Blues", Some(1)),
        ];
        assert!(!GenreOrder::Albums.available(&genres));
        assert!(GenreOrder::Songs.available(&genres));
        let names = |order: GenreOrder, descending| {
            order
                .sorted(&genres, descending)
                .into_iter()
                .map(|g| g.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(GenreOrder::Songs, false), ["Blues", "jazz", "Rock"]);
        assert_eq!(names(GenreOrder::Songs, true), ["jazz", "Blues", "Rock"]);
        assert_eq!(names(GenreOrder::Name, true), ["Rock", "jazz", "Blues"]);
    }
}
