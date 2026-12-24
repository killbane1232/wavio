use super::mapping::{self, items, list, text};
use super::transport::FIELDS;
use super::{Client, Result, ServerType, Track};
use reqwest::Method;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const STALE: &str = "Playlist has changed";
const COUNT: &str = "20";

impl Client {
    pub fn rate(&self, id: &str, stars: u8) -> Result<()> {
        if stars > 5 {
            return Err("Invalid rating".into());
        }
        if self.kind() == ServerType::Jellyfin {
            self.jelly_send(
                Method::POST,
                &["Users", self.user_id(), "Items", id, "Rating"],
                &[("Likes", if stars >= 3 { "true" } else { "false" })],
                None,
            )?;
        } else {
            self.sub("setRating", &[("id", id), ("rating", &stars.to_string())])?;
        }
        Ok(())
    }

    pub fn remove_from_playlist(
        &self,
        playlist_id: &str,
        index: usize,
        track: &Track,
    ) -> Result<()> {
        if self.kind() == ServerType::Jellyfin {
            let path = ["Playlists", playlist_id, "Items"];
            let rsp = self.jelly_get(&path, &[("UserId", self.user_id())])?;
            let entries = mapping::jelly_list(&rsp)?;
            let item = entries
                .get(index)
                .filter(|entry| text(&entry["Id"]) == track.id)
                .ok_or(STALE)?;
            let mut entry_id = text(&item["PlaylistItemId"]);
            if entry_id.is_empty() {
                if entries
                    .iter()
                    .filter(|entry| text(&entry["Id"]) == track.id)
                    .count()
                    != 1
                {
                    return Err(STALE.into());
                }
                entry_id.clone_from(&track.id);
            }
            self.jelly_send(Method::DELETE, &path, &[("EntryIds", &entry_id)], None)?;
        } else {
            let rsp = self.sub("getPlaylist", &[("id", playlist_id)])?;
            let item = list(&rsp["playlist"]["entry"]).get(index).ok_or(STALE)?;
            if text(&item["id"]) != track.id {
                return Err(STALE.into());
            }
            self.sub(
                "updatePlaylist",
                &[
                    ("playlistId", playlist_id),
                    ("songIndexToRemove", &index.to_string()),
                ],
            )?;
        }
        Ok(())
    }

    pub fn similar(&self, id: &str) -> Result<Vec<Track>> {
        let sonic = *self.sonic.get_or_init(|| {
            if self.kind() == ServerType::Jellyfin {
                return self.jelly_get(&["AudioMuseAI", "info"], &[]).is_ok();
            }
            self.sub("getOpenSubsonicExtensions", &[]).is_ok_and(|rsp| {
                list(&rsp["openSubsonicExtensions"])
                    .iter()
                    .any(|e| e["name"] == "sonicSimilarity")
            })
        });
        if sonic && let Ok(songs) = self.sonic_matches(id) {
            let matches = unique_matches(id, songs);
            if !matches.is_empty() {
                return Ok(matches);
            }
        }
        let tracks = if self.kind() == ServerType::Jellyfin {
            match self.jelly_get(
                &["Items", id, "Similar"],
                &[
                    ("UserId", self.user_id()),
                    ("Fields", FIELDS),
                    ("Limit", COUNT),
                ],
            ) {
                Ok(data) => mapping::jelly_list(&data)?
                    .iter()
                    .filter_map(mapping::jelly_track)
                    .collect(),
                Err(error) if error == "HTTP 404" => Vec::new(),
                Err(error) => return Err(error),
            }
        } else {
            match self.sub("getSimilarSongs2", &[("id", id), ("count", COUNT)]) {
                Ok(data) => items(&data["similarSongs2"]["song"], mapping::track),
                Err(error) if error == "Subsonic 70" => Vec::new(),
                Err(error) => return Err(error),
            }
        };
        Ok(unique_matches(id, tracks))
    }

    fn sonic_matches(&self, id: &str) -> Result<Vec<Track>> {
        if self.kind() == ServerType::Jellyfin {
            let response = self.jelly_get(
                &["AudioMuseAI", "similar_tracks"],
                &[("item_id", id), ("n", COUNT)],
            )?;
            let ids: Vec<_> = list(&response)
                .iter()
                .filter_map(|m| m["item_id"].as_str())
                .filter(|s| !s.is_empty() && *s != id)
                .take(20)
                .collect();
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let songs =
                self.jelly_items("Audio", &[("Ids", &ids.join(","))], mapping::jelly_track)?;
            let mut by_id: HashMap<_, _> = songs.into_iter().map(|t| (t.id.clone(), t)).collect();
            return Ok(ids.into_iter().filter_map(|id| by_id.remove(id)).collect());
        }
        let response = self.sub("getSonicSimilarTracks", &[("id", id), ("count", COUNT)])?;
        Ok(list(&response["sonicMatch"])
            .iter()
            .filter_map(|item: &Value| mapping::track(&item["entry"]))
            .collect())
    }
}

fn unique_matches(id: &str, mut songs: Vec<Track>) -> Vec<Track> {
    let mut seen = HashSet::new();
    songs.retain(|track| track.id != id && seen.insert(track.id.clone()));
    songs
}
