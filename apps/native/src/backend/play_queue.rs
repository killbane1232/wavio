use super::{Client, Result, ServerType, Track, mapping};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct SavedQueue {
    pub tracks: Vec<Track>,
    pub index: usize,
    pub position_ms: u64,
    pub changed_ms: Option<u64>,
}

impl Client {
    pub fn play_queue(&self) -> Result<Option<SavedQueue>> {
        if self.kind() == ServerType::Jellyfin {
            return Ok(None);
        }
        let rsp = self.sub("getPlayQueue", &[])?;
        let saved = &rsp["playQueue"];
        let tracks = mapping::items(&saved["entry"], mapping::track);
        if tracks.is_empty() {
            return Ok(None);
        }
        let current = mapping::text(&saved["current"]);
        // Prefer track ids, even numeric ids. Older Navidrome sends an index instead.
        let index = tracks
            .iter()
            .position(|t| t.id == current)
            .or_else(|| usize::try_from(saved["current"].as_u64()?).ok())
            .filter(|&i| i < tracks.len())
            .unwrap_or_default();
        let changed_ms = saved["changed"]
            .as_str()
            .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            .and_then(|date| u64::try_from(date.unix_timestamp_nanos() / 1_000_000).ok());
        Ok(Some(SavedQueue {
            tracks,
            index,
            position_ms: mapping::number(&saved["position"]),
            changed_ms,
        }))
    }

    pub fn save_queue(&self, ids: &[String], current: &str, position_ms: u64) -> Result<()> {
        if self.kind() == ServerType::Jellyfin || !ids.iter().any(|id| id == current) {
            return Err("Invalid play queue".into());
        }
        // The ids belong in the post body. A typical library queue exceeds the URL size limit.
        let position = position_ms.to_string();
        let mut pairs: Vec<_> = ids.iter().map(|id| ("id", id.as_str())).collect();
        pairs.extend([("current", current), ("position", &position)]);
        self.sub_post_form("savePlayQueue", &pairs)?;
        Ok(())
    }

    pub fn continuation(
        &self,
        seed: &Track,
        queued: &std::collections::HashSet<String>,
    ) -> Vec<Track> {
        let mut tracks = self.similar(&seed.id).unwrap_or_default();
        tracks.retain(|t| !queued.contains(&t.id));
        if tracks.is_empty() && !seed.artist.is_empty() {
            tracks = if self.kind() == ServerType::Jellyfin {
                if seed.artist_id.is_empty() {
                    return Vec::new();
                }
                self.jelly_items(
                    "Audio",
                    &[
                        ("ArtistIds", &seed.artist_id),
                        ("SortBy", "PlayCount"),
                        ("SortOrder", "Descending"),
                        ("Limit", "20"),
                    ],
                    mapping::jelly_track,
                )
                .unwrap_or_default()
            } else {
                self.sub("getTopSongs", &[("artist", &seed.artist), ("count", "20")])
                    .map(|rsp| mapping::items(&rsp["topSongs"]["song"], mapping::track))
                    .unwrap_or_default()
            };
        }
        tracks
    }
}
