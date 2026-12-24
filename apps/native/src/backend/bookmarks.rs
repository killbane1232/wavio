use super::{Client, Method, Result, ServerType, Track, mapping};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub track: Track,
    pub position_ms: u64,
    pub remote: bool,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.starts_with("radio:") && !id.contains("://")
}

impl Bookmark {
    pub fn new(mut track: Track, position_ms: u64) -> Option<Self> {
        if !valid_id(&track.id) {
            return None;
        }
        // External podcasts resolve via the account's existing stream table.
        // Never copy the stream or a signed artwork URL into a bookmark.
        track.cover = track.cover.filter(|id| valid_id(id));
        for field in [
            &mut track.album_id,
            &mut track.artist_id,
            &mut track.title,
            &mut track.artist,
            &mut track.album,
            &mut track.genre,
            &mut track.suffix,
        ] {
            if field.contains("://") {
                field.clear();
            }
        }
        let position_ms = if track.duration > 0 {
            position_ms.min(track.duration.saturating_mul(1000))
        } else {
            position_ms
        };
        Some(Self {
            track,
            position_ms,
            remote: false,
        })
    }

    pub fn seconds(&self) -> f64 {
        self.position_ms as f64 / 1000.
    }

    pub fn near(&self, other: &Self) -> bool {
        self.track.id == other.track.id && self.position_ms.abs_diff(other.position_ms) <= 1000
    }
}

impl Client {
    pub fn supports_bookmarks(&self) -> bool {
        matches!(
            self.kind(),
            ServerType::OpenSubsonic | ServerType::Navidrome
        )
    }

    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        if !self.supports_bookmarks() {
            return Ok(vec![]);
        }
        let response = self.sub("getBookmarks", &[])?;
        let entries = response["bookmarks"]
            .as_object()
            .ok_or("Invalid bookmark response")?;
        Ok(entries
            .get("bookmark")
            .map(mapping::list)
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| {
                let track = mapping::track(&entry["entry"])?;
                let mut mark = Bookmark::new(track, mapping::number(&entry["position"]))?;
                mark.remote = true;
                Some(mark)
            })
            .collect())
    }

    fn check_bookmark(&self, id: &str) -> Result<()> {
        if !self.supports_bookmarks()
            || !valid_id(id)
            || ["local-track:", "rss:", "taddy:"]
                .iter()
                .any(|prefix| id.starts_with(prefix))
        {
            return Err("Not a server bookmark".into());
        }
        Ok(())
    }

    pub fn create_bookmark(&self, mark: &Bookmark) -> Result<()> {
        self.check_bookmark(&mark.track.id)?;
        self.sub_request(
            Method::POST,
            "createBookmark",
            &[
                ("id", &mark.track.id),
                ("position", &mark.position_ms.to_string()),
            ],
        )?;
        Ok(())
    }

    pub fn delete_bookmark(&self, id: &str) -> Result<()> {
        self.check_bookmark(id)?;
        self.sub("deleteBookmark", &[("id", id)])?;
        Ok(())
    }
}
