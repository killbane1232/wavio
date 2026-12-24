mod actions;
mod bookmarks;
pub use bookmarks::Bookmark;
mod discovery;
mod feeds;
pub use discovery::{
    Episode, Podcast, radio_search, radio_top, taddy_episodes, taddy_search, validate_taddy,
};
pub use feeds::{feed_episodes, read_feed};
mod mapping;
mod play_queue;
mod transport;

#[cfg(test)]
mod tests;

use mapping::{items, number, text};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
pub use transport::{AUTH_ERROR, Client};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Hash, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerType {
    #[default]
    Navidrome,
    OpenSubsonic,
    Jellyfin,
}

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AlbumOrder {
    Newest,
    Recent,
    Frequent,
    Random,
    Alphabetical,
    Starred,
}

fn jelly_track_order(sort: &str) -> (&'static str, &'static str) {
    let (field, direction) = match sort.strip_suffix("Desc") {
        Some(field) => (field, "Descending"),
        None => (sort.trim_end_matches("Asc"), "Ascending"),
    };
    let keys = match field {
        "addedAt" => "DateCreated",
        "alphabetical" => "SortName",
        "artist" => "Artist,Album,ParentIndexNumber,IndexNumber",
        "albumArtist" => "AlbumArtist,Album,ParentIndexNumber,IndexNumber",
        "album" => "Album,ParentIndexNumber,IndexNumber",
        "year" => "ProductionYear,SortName",
        "duration" => "Runtime",
        "playCount" => "PlayCount",
        _ => return ("SortName", "Ascending"),
    };
    (keys, direction)
}

#[derive(Clone, Copy, Hash, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    Track,
    Album,
    Artist,
}

#[derive(Clone, Default)]
pub struct Stream {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub podcast: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub audiobook: bool,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub artist_id: String,
    pub album_id: String,
    pub duration: u64,
    pub cover: Option<String>,
    pub starred: bool,
    pub rating: u8,
    pub track: u32,
    pub year: u32,
    pub genre: String,
    pub suffix: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub codec: String,
    pub bitrate: u32,
    pub sample_rate: u32,
    #[serde(skip_serializing_if = "crate::sound::ReplayGain::empty")]
    pub replay_gain: crate::sound::ReplayGain,
}

impl Track {
    pub fn imported(&self) -> bool {
        self.id.starts_with("rustio-import:")
    }

    pub fn spoken(&self) -> bool {
        self.podcast || self.audiobook
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artist_id: String,
    pub count: usize,
    pub year: u32,
    pub duration: u64,
    pub cover: Option<String>,
    pub starred: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Artist {
    pub id: String,
    pub name: String,
    pub count: usize,
    pub cover: Option<String>,
    pub starred: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Genre {
    pub name: String,
    pub songs: Option<u64>,
    pub albums: Option<u64>,
}

impl Genre {
    fn from_server(item: &serde_json::Value, jellyfin: bool) -> Option<Self> {
        let count = |key: &str| {
            let value = &item[key];
            value.as_u64().or_else(|| value.as_str()?.parse().ok())
        };
        let (name, songs, albums) = if jellyfin {
            (
                text(&item["Name"]),
                count("SongCount").or_else(|| count("RecursiveItemCount")),
                count("AlbumCount"),
            )
        } else {
            (
                text(&item["value"]),
                count("songCount"),
                count("albumCount"),
            )
        };
        (!name.trim().is_empty()).then_some(Self {
            name,
            songs,
            albums,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playlist {
    pub smart: bool,
    pub id: String,
    pub name: String,
    pub owner: String,
    pub count: usize,
    pub duration: u64,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Station {
    pub id: String,
    pub name: String,
    pub url: String,
    pub image: Option<String>,
    pub homepage: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<Artist>,
}

impl Client {
    pub fn albums(&self, order: AlbumOrder, offset: usize, limit: usize) -> Result<Vec<Album>> {
        let (sub, jelly, direction) = match order {
            AlbumOrder::Alphabetical => ("alphabeticalByName", "SortName", "Ascending"),
            AlbumOrder::Newest => ("newest", "DateCreated", "Descending"),
            AlbumOrder::Starred => ("starred", "SortName", "Ascending"),
            AlbumOrder::Random => ("random", "Random", "Ascending"),
            AlbumOrder::Recent => ("recent", "DatePlayed", "Descending"),
            AlbumOrder::Frequent => ("frequent", "PlayCount", "Descending"),
        };
        let limit = limit.min(500);
        if self.kind() == ServerType::Jellyfin {
            if matches!(order, AlbumOrder::Recent | AlbumOrder::Frequent) {
                return self.played_albums(order, offset, limit);
            }
            let start = offset.to_string();
            let size = limit.to_string();
            let mut query = vec![
                ("SortBy", jelly),
                ("SortOrder", direction),
                ("StartIndex", &start),
                ("Limit", &size),
            ];
            if order == AlbumOrder::Starred {
                query.push(("Filters", "IsFavorite"));
            }
            return self.jelly_items("MusicAlbum", &query, mapping::jelly_album);
        }
        let response = self.sub(
            "getAlbumList2",
            &[
                ("type", sub),
                ("size", &limit.to_string()),
                ("offset", &offset.to_string()),
            ],
        )?;
        Ok(items(&response["albumList2"]["album"], mapping::album))
    }

    // Jellyfin records actual listening history on tracks, never on albums.
    fn played_albums(&self, order: AlbumOrder, offset: usize, limit: usize) -> Result<Vec<Album>> {
        let mut history: BTreeMap<String, (u64, String)> = BTreeMap::new();
        let mut start = 0;
        let mut last_id = None;
        loop {
            let response = self.jelly_get(
                &["Items"],
                &[
                    ("UserId", self.user_id()),
                    ("Recursive", "true"),
                    ("IncludeItemTypes", "Audio"),
                    ("Filters", "IsPlayed"),
                    ("EnableImages", "false"),
                    ("SortBy", "DatePlayed"),
                    ("SortOrder", "Descending"),
                    ("StartIndex", &start.to_string()),
                    ("Limit", "1000"),
                ],
            )?;
            let tracks = mapping::jelly_list(&response)?;
            let id = tracks.last().map(|t| text(&t["Id"]));
            if id == last_id {
                break;
            }
            last_id = id;
            for track in tracks {
                let album_id = text(&track["AlbumId"]);
                if album_id.is_empty() {
                    continue;
                }
                let user = &track["UserData"];
                let (plays, date) = history.entry(album_id).or_default();
                *plays = plays.saturating_add(number(&user["PlayCount"]));
                if let Some(last) = user["LastPlayedDate"]
                    .as_str()
                    .filter(|last| *last > date.as_str())
                {
                    *date = last.to_owned();
                }
            }
            start += tracks.len();
            if tracks.len() < 1000 {
                break;
            }
        }
        let mut ranking: Vec<_> = history
            .into_iter()
            .filter(|(_, (_, date))| order == AlbumOrder::Frequent || !date.is_empty())
            .collect();
        ranking.sort_by(|(_, a), (_, b)| {
            if order == AlbumOrder::Frequent {
                b.cmp(a)
            } else {
                b.1.cmp(&a.1)
            }
        });
        let page: Vec<_> = ranking
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(id, _)| id)
            .collect();
        let mut result = Vec::new();
        for group in page.chunks(100) {
            let albums = self.jelly_items(
                "MusicAlbum",
                &[("Ids", &group.join(","))],
                mapping::jelly_album,
            )?;
            let mut by_id: BTreeMap<_, _> = albums.into_iter().map(|a| (a.id.clone(), a)).collect();
            result.extend(group.iter().filter_map(|id| by_id.remove(id)));
        }
        Ok(result)
    }

    pub fn album(&self, id: &str) -> Result<Vec<Track>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_items(
                "Audio",
                &[
                    ("ParentId", id),
                    ("SortBy", "ParentIndexNumber,IndexNumber,SortName"),
                ],
                mapping::jelly_track,
            );
        }
        let response = self.sub("getAlbum", &[("id", id)])?;
        Ok(items(&response["album"]["song"], mapping::track))
    }

    pub fn artists(&self) -> Result<Vec<Artist>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_artists(&["Artists", "AlbumArtists"], &[("SortBy", "SortName")]);
        }
        let response = self.sub("getArtists", &[])?;
        Ok(mapping::list(&response["artists"]["index"])
            .iter()
            .flat_map(|group| items(&group["artist"], mapping::artist))
            .collect())
    }

    pub fn artist(&self, id: &str) -> Result<Vec<Album>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_items(
                "MusicAlbum",
                &[
                    ("ArtistIds", id),
                    ("SortBy", "PremiereDate,ProductionYear,SortName"),
                    ("SortOrder", "Descending"),
                ],
                mapping::jelly_album,
            );
        }
        let response = self.sub("getArtist", &[("id", id)])?;
        Ok(items(&response["artist"]["album"], mapping::album))
    }

    pub fn genres(&self) -> Result<Vec<Genre>> {
        let jellyfin = self.kind() == ServerType::Jellyfin;
        let response;
        let genres = if jellyfin {
            response = self.jelly_get(
                &["MusicGenres"],
                &[
                    ("UserId", self.user_id()),
                    ("Fields", "ChildCount,RecursiveItemCount"),
                ],
            )?;
            mapping::jelly_list(&response)?
        } else {
            response = self.sub("getGenres", &[])?;
            mapping::list(&response["genres"]["genre"])
        };
        Ok(genres
            .iter()
            .filter_map(|g| Genre::from_server(g, jellyfin))
            .collect())
    }

    pub fn genre(&self, name: &str, offset: usize, limit: usize) -> Result<Vec<Track>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_items(
                "Audio",
                &[
                    ("Genres", name),
                    ("SortBy", "SortName"),
                    ("StartIndex", &offset.to_string()),
                    ("Limit", &limit.to_string()),
                ],
                mapping::jelly_track,
            );
        }
        let response = self.sub(
            "getSongsByGenre",
            &[
                ("genre", name),
                ("offset", &offset.to_string()),
                ("count", &limit.to_string()),
            ],
        )?;
        Ok(items(&response["songsByGenre"]["song"], mapping::track))
    }

    pub fn songs(&self, offset: usize, limit: usize) -> Result<Vec<Track>> {
        self.track_page("", "", offset, limit)
    }

    pub fn track_page(
        &self,
        query: &str,
        sort: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<Track>> {
        if limit == 0 {
            return Ok(vec![]);
        }
        if self.kind() == ServerType::Jellyfin {
            if !query.is_empty() {
                return self.jelly_track_search(query, offset, limit);
            }
            let (keys, direction) = jelly_track_order(sort);
            return self.jelly_items(
                "Audio",
                &[
                    ("SortBy", keys),
                    ("SortOrder", direction),
                    ("StartIndex", &offset.to_string()),
                    ("Limit", &limit.to_string()),
                    ("EnableTotalRecordCount", "false"),
                ],
                mapping::jelly_track,
            );
        }
        let response = self.sub(
            "search3",
            &[
                ("query", query),
                ("artistCount", "0"),
                ("albumCount", "0"),
                ("songOffset", &offset.to_string()),
                ("songCount", &limit.to_string()),
            ],
        )?;
        Ok(items(&response["searchResult3"]["song"], mapping::track))
    }

    fn jelly_track_search(&self, query: &str, offset: usize, limit: usize) -> Result<Vec<Track>> {
        // Jellyfin matches only the item's own name. Search the same fixed window
        // of songs, artists and albums before slicing each page to keep offsets stable.
        let audio = |filter, value: &str| {
            self.jelly_items(
                "Audio",
                &[
                    (filter, value),
                    ("Limit", "200"),
                    ("SortBy", "SortName"),
                    ("SortOrder", "Ascending"),
                    ("EnableTotalRecordCount", "false"),
                ],
                mapping::jelly_track,
            )
        };
        let mut matches = audio("SearchTerm", query)?;
        let hints = [
            ("SearchTerm", query),
            ("Limit", "5"),
            ("EnableTotalRecordCount", "false"),
        ];
        let artist_ids = self
            .jelly_artists(&["Artists"], &hints)?
            .into_iter()
            .map(|artist| artist.id)
            .collect::<Vec<_>>();
        let album_ids = self
            .jelly_items("MusicAlbum", &hints, mapping::jelly_album)?
            .into_iter()
            .map(|album| album.id)
            .collect::<Vec<_>>();
        for (filter, ids) in [("ArtistIds", artist_ids), ("AlbumIds", album_ids)] {
            if !ids.is_empty() {
                matches.extend(audio(filter, &ids.join(","))?);
            }
        }
        let mut seen = HashSet::new();
        matches.retain(|track| seen.insert(track.id.clone()));
        matches.sort_by_cached_key(|track| track.title.to_lowercase());
        Ok(matches.into_iter().skip(offset).take(limit).collect())
    }

    pub fn random_songs(&self, limit: usize) -> Result<Vec<Track>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_items(
                "Audio",
                &[("SortBy", "Random"), ("Limit", &limit.to_string())],
                mapping::jelly_track,
            );
        }
        let response = self.sub("getRandomSongs", &[("size", &limit.min(500).to_string())])?;
        Ok(items(&response["randomSongs"]["song"], mapping::track))
    }

    pub fn search(&self, query: &str) -> Result<Library> {
        if self.kind() == ServerType::Jellyfin {
            let params = [
                ("SearchTerm", query),
                ("Limit", "50"),
                ("EnableTotalRecordCount", "false"),
            ];
            return Ok(Library {
                tracks: self.jelly_items("Audio", &params, mapping::jelly_track)?,
                albums: self.jelly_items("MusicAlbum", &params, mapping::jelly_album)?,
                artists: self.jelly_artists(&["Artists"], &params)?,
            });
        }
        let response = self.sub(
            "search3",
            &[
                ("query", query),
                ("artistCount", "50"),
                ("albumCount", "50"),
                ("songCount", "50"),
            ],
        )?;
        Ok(mapping::library(&response["searchResult3"]))
    }

    pub fn favorites(&self) -> Result<Library> {
        if self.kind() == ServerType::Jellyfin {
            let params = [("Filters", "IsFavorite"), ("SortBy", "SortName")];
            let mut artists = self.jelly_artists(&["Artists"], &[("SortBy", "SortName")])?;
            artists.retain(|a| a.starred);
            return Ok(Library {
                tracks: self.jelly_items("Audio", &params, mapping::jelly_track)?,
                albums: self.jelly_items("MusicAlbum", &params, mapping::jelly_album)?,
                artists,
            });
        }
        let response = self.sub("getStarred2", &[])?;
        let mut library = mapping::library(&response["starred2"]);
        for t in &mut library.tracks {
            t.starred = true;
        }
        for a in &mut library.albums {
            a.starred = true;
        }
        for a in &mut library.artists {
            a.starred = true;
        }
        Ok(library)
    }

    pub fn star(&self, kind: ItemKind, id: &str, starred: bool) -> Result<()> {
        if self.kind() == ServerType::Jellyfin {
            let method = if starred {
                Method::POST
            } else {
                Method::DELETE
            };
            self.jelly_send(
                method,
                &["Users", self.user_id(), "FavoriteItems", id],
                &[],
                None,
            )?;
        } else {
            let param = match kind {
                ItemKind::Track => "id",
                ItemKind::Album => "albumId",
                ItemKind::Artist => "artistId",
            };
            self.sub(if starred { "star" } else { "unstar" }, &[(param, id)])?;
        }
        Ok(())
    }

    pub fn scrobble_at(&self, id: &str, submission: bool, position_seconds: u64) -> Result<()> {
        if self.kind() == ServerType::Jellyfin {
            let path: &[&str] = if submission {
                &["Sessions", "Playing", "Stopped"]
            } else {
                &["Sessions", "Playing"]
            };
            let body = if submission {
                json!({"ItemId":id, "PositionTicks":position_seconds.saturating_mul(10_000_000)})
            } else {
                json!({"ItemId":id, "CanSeek":true, "IsPaused":false})
            };
            self.jelly_send(Method::POST, path, &[], Some(body))?;
        } else {
            self.sub(
                "scrobble",
                &[("id", id), ("submission", &submission.to_string())],
            )?;
        }
        Ok(())
    }

    pub fn stations(&self) -> Result<Vec<Station>> {
        if self.kind() == ServerType::Jellyfin {
            return Ok(Vec::new());
        }
        let response = self.sub("getInternetRadioStations", &[])?;
        Ok(items(
            &response["internetRadioStations"]["internetRadioStation"],
            mapping::station,
        ))
    }

    pub fn lyrics(&self, track: &Track) -> Result<String> {
        if self.kind() == ServerType::Jellyfin {
            return match self.jelly_get(&["Audio", &track.id, "Lyrics"], &[]) {
                Ok(response) => Ok(mapping::jelly_lyrics(&response["Lyrics"])),
                Err(message) if message == "HTTP 404" => Ok(String::new()),
                Err(message) => Err(message),
            };
        }
        match self.sub(
            "getLyricsBySongId",
            &[("id", &track.id), ("enhanced", "true")],
        ) {
            Ok(response) => {
                let lines = mapping::structured_lyrics(&response["lyricsList"]["structuredLyrics"]);
                if !lines.trim().is_empty() {
                    return Ok(lines);
                }
            }
            Err(message)
                if matches!(
                    message.as_str(),
                    "HTTP 404" | "HTTP 501" | "Subsonic 0" | "Subsonic 70"
                ) => {}
            Err(message) => return Err(message),
        }
        match self.sub(
            "getLyrics",
            &[("artist", &track.artist), ("title", &track.title)],
        ) {
            Ok(response) => Ok(text(&response["lyrics"]["value"])),
            Err(message) if message == "Subsonic 70" => Ok(String::new()),
            Err(message) => Err(message),
        }
    }

    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        if self.kind() == ServerType::Jellyfin {
            return self.jelly_items(
                "Playlist",
                &[("SortBy", "SortName")],
                mapping::jelly_playlist,
            );
        }
        let response = self.sub("getPlaylists", &[])?;
        Ok(items(&response["playlists"]["playlist"], mapping::playlist))
    }

    pub fn playlist(&self, id: &str) -> Result<Vec<Track>> {
        if self.kind() == ServerType::Jellyfin {
            let response = self.jelly_get(
                &["Playlists", id, "Items"],
                &[("UserId", self.user_id()), ("Fields", transport::FIELDS)],
            )?;
            return Ok(mapping::jelly_list(&response)?
                .iter()
                .filter_map(mapping::jelly_track)
                .collect());
        }
        let response = self.sub("getPlaylist", &[("id", id)])?;
        Ok(items(&response["playlist"]["entry"], mapping::track))
    }

    pub fn create_playlist(&self, name: &str, ids: &[String]) -> Result<()> {
        let (first, rest) = ids.split_at(ids.len().min(100));
        let id = if self.kind() == ServerType::Jellyfin {
            let joined = first.join(",");
            let mut params = vec![
                ("Name", name),
                ("UserId", self.user_id()),
                ("MediaType", "Audio"),
            ];
            if !first.is_empty() {
                params.push(("Ids", &joined));
            }
            let response = self.jelly_send(Method::POST, &["Playlists"], &params, None)?;
            text(&response["Id"])
        } else {
            let mut params = vec![("name", name)];
            params.extend(first.iter().map(|id| ("songId", id.as_str())));
            let response = self.sub("createPlaylist", &params)?;
            text(&response["playlist"]["id"])
        };
        if !rest.is_empty() {
            if id.is_empty() {
                return Err("The server did not return the new playlist ID".into());
            }
            self.add_to_playlist(&id, rest)?;
        }
        Ok(())
    }

    pub fn add_to_playlist(&self, id: &str, ids: &[String]) -> Result<()> {
        for batch in ids.chunks(100) {
            if self.kind() == ServerType::Jellyfin {
                self.jelly_send(
                    Method::POST,
                    &["Playlists", id, "Items"],
                    &[("Ids", &batch.join(",")), ("UserId", self.user_id())],
                    None,
                )?;
            } else {
                let mut params = vec![("playlistId", id)];
                params.extend(batch.iter().map(|song| ("songIdToAdd", song.as_str())));
                self.sub("updatePlaylist", &params)?;
            }
        }
        Ok(())
    }

    pub fn delete_playlist(&self, id: &str) -> Result<()> {
        if self.kind() == ServerType::Jellyfin {
            self.jelly_send(Method::DELETE, &["Items", id], &[], None)?;
        } else {
            self.sub("deletePlaylist", &[("id", id)])?;
        }
        Ok(())
    }
}
