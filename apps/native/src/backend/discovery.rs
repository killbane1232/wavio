use super::mapping::{list, media_url, number, text};
use super::transport::{http_client, request_json};
use super::{Client, Result, ServerType, Station, Track};
use rand::seq::IteratorRandom;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Podcast {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub cover: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub track: Track,
    pub url: Option<String>,
}

fn radio_mirror(servers: &Value) -> Option<String> {
    list(servers)
        .iter()
        .filter_map(|s| s["name"].as_str())
        .filter(|name| {
            name.ends_with(".api.radio-browser.info")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
        })
        .choose(&mut rand::thread_rng())
        .map(|host| format!("https://{host}"))
}

pub fn radio_search(name: &str, offset: usize, limit: usize) -> Result<Vec<Station>> {
    search_stations(name, "clickcount", offset, limit)
}

pub fn radio_top(offset: usize, limit: usize) -> Result<Vec<Station>> {
    search_stations("", "votes", offset, limit)
}

fn search_stations(name: &str, order: &str, offset: usize, limit: usize) -> Result<Vec<Station>> {
    static MIRROR: OnceLock<String> = OnceLock::new();
    const FALLBACK: &str = "https://de2.api.radio-browser.info";
    let http = http_client()?;
    let mirror = MIRROR.get_or_init(|| {
        request_json(
            http.get("https://all.api.radio-browser.info/json/servers")
                .timeout(Duration::from_secs(5)),
        )
        .ok()
        .and_then(|data| radio_mirror(&data))
        .unwrap_or_else(|| FALLBACK.into())
    });
    let search = |base: &str| {
        let request = http.get(format!("{base}/json/stations/search")).query(&[
            ("hidebroken", "true"),
            ("order", order),
            ("reverse", "true"),
            ("offset", &offset.to_string()),
            ("limit", &limit.to_string()),
        ]);
        request_json(if name.trim().is_empty() {
            request
        } else {
            request.query(&[("name", name.trim())])
        })
    };
    let response = match search(mirror) {
        Err(_) if mirror != FALLBACK => search(FALLBACK)?,
        value => value?,
    };
    let stations = response
        .as_array()
        .ok_or("Invalid Radio Browser response")?;
    Ok(stations
        .iter()
        .filter_map(|value| {
            Some(Station {
                id: value["stationuuid"].as_str()?.to_owned(),
                name: text(&value["name"]),
                image: media_url(&value["favicon"]),
                homepage: text(&value["homepage"]),
                url: media_url(&value["url_resolved"]).or_else(|| media_url(&value["url"]))?,
            })
        })
        .collect())
}

fn taddy(user_id: &str, key: &str, query: &str, variables: Value) -> Result<Value> {
    if user_id.trim().is_empty() || key.trim().is_empty() {
        return Err("Missing Taddy credentials".into());
    }
    let mut response = request_json(
        http_client()?
            .post("https://api.taddy.org")
            .header("X-USER-ID", user_id.trim())
            .header("X-API-KEY", key.trim())
            .json(&json!({"query":query,"variables":variables})),
    )?;
    if let Some(error) = list(&response["errors"]).first() {
        return Err(match error["code"].as_str() {
            Some("API_KEY_INVALID" | "REQUIRES_USER_AUTHENTICATION") => "Invalid Taddy credentials",
            Some("API_RATE_LIMIT_EXCEEDED") => "Taddy rate limit exceeded",
            _ => "Taddy request failed",
        }
        .into());
    }
    response
        .get_mut("data")
        .filter(|data| data.is_object())
        .map(Value::take)
        .ok_or_else(|| "Invalid Taddy response".into())
}

pub fn taddy_search(user_id: &str, key: &str, query: &str) -> Result<Vec<Podcast>> {
    let query = query.trim();
    let (document, variables) = if query.is_empty() {
        (
            r#"query { results: getPopularContent(page: 1, limitPerPage: 25) {
            podcastSeries { uuid name authorName imageUrl description(shouldStripHtmlTags: true) }
        } }"#,
            json!({}),
        )
    } else {
        (
            r#"query($term: String) {
            results: search(term: $term, page: 1, limitPerPage: 25, filterForTypes: [PODCASTSERIES]) {
                podcastSeries { uuid name authorName imageUrl description(shouldStripHtmlTags: true) }
            }
        }"#,
            json!({"term": query}),
        )
    };
    let response = taddy(user_id, key, document, variables)?;
    Ok(list(&response["results"]["podcastSeries"])
        .iter()
        .filter_map(|show| {
            Some(Podcast {
                id: show["uuid"].as_str()?.to_owned(),
                title: text(&show["name"]),
                author: text(&show["authorName"]),
                description: text(&show["description"]),
                cover: media_url(&show["imageUrl"]),
            })
        })
        .collect())
}

pub fn taddy_episodes(user_id: &str, key: &str, id: &str) -> Result<Vec<Episode>> {
    let response = taddy(
        user_id,
        key,
        r#"query($uuid: ID) {
        getPodcastSeries(uuid: $uuid) {
            name imageUrl authorName
            episodes(page: 1, limitPerPage: 25) { uuid name duration audioUrl imageUrl }
        }
    }"#,
        json!({"uuid": id}),
    )?;
    let show = &response["getPodcastSeries"];
    Ok(list(&show["episodes"])
        .iter()
        .filter_map(|episode| {
            Some(Episode {
                track: Track {
                    id: format!("taddy:{}", episode["uuid"].as_str()?),
                    title: text(&episode["name"]),
                    artist: text(&show["authorName"]),
                    album: text(&show["name"]),
                    duration: number(&episode["duration"]),
                    cover: media_url(&episode["imageUrl"]).or_else(|| media_url(&show["imageUrl"])),
                    ..Default::default()
                },
                url: Some(media_url(&episode["audioUrl"])?),
            })
        })
        .collect())
}

impl Client {
    fn server_media(&self, name: &str, params: &[(&str, &str)]) -> Result<Value> {
        if self.kind() == ServerType::Jellyfin {
            return Err("Not supported on Jellyfin".into());
        }
        self.sub(name, params)
    }

    pub fn audiobooks(&self, offset: usize, count: usize) -> Result<Vec<Track>> {
        if self.kind() != ServerType::Jellyfin {
            return Ok(vec![]);
        }
        self.jelly_items(
            "AudioBook",
            &[
                ("SortBy", "SortName"),
                ("SortOrder", "Ascending"),
                ("StartIndex", &offset.to_string()),
                ("Limit", &count.to_string()),
            ],
            |item| {
                let mut book = super::mapping::jelly_track(item)?;
                book.audiobook = true;
                Some(book)
            },
        )
    }

    pub fn podcasts(&self) -> Result<Vec<Podcast>> {
        if self.kind() == ServerType::Jellyfin {
            return Ok(Vec::new());
        }
        let response = self.sub("getPodcasts", &[("includeEpisodes", "false")])?;
        Ok(list(&response["podcasts"]["channel"])
            .iter()
            .filter_map(|show| {
                let id = text(&show["id"]);
                if id.is_empty() {
                    return None;
                }
                Some(Podcast {
                    id,
                    title: text(&show["title"]),
                    author: text(&show["author"]),
                    description: text(&show["description"]),
                    cover: show["coverArt"].as_str().map(str::to_owned),
                })
            })
            .collect())
    }

    pub fn episodes(&self, id: &str) -> Result<Vec<Episode>> {
        let response =
            self.server_media("getPodcasts", &[("includeEpisodes", "true"), ("id", id)])?;
        let Some(channel) = list(&response["podcasts"]["channel"])
            .iter()
            .find(|show| text(&show["id"]) == id)
        else {
            return Ok(Vec::new());
        };
        Ok(list(&channel["episode"])
            .iter()
            .filter_map(|episode| {
                let mut track = super::mapping::track(episode)?;
                let stream_id = text(&episode["streamId"]);
                if stream_id.is_empty() {
                    return None;
                }
                track.id = stream_id;
                if track.album.is_empty() {
                    track.album = text(&channel["title"]);
                }
                if track.cover.is_none() {
                    track.cover = channel["coverArt"].as_str().map(str::to_owned);
                }
                Some(Episode { track, url: None })
            })
            .collect())
    }

    pub fn add_podcast(&self, url: &str) -> Result<()> {
        let url = media_url(&json!(url)).ok_or("Invalid podcast URL")?;
        self.server_media("createPodcastChannel", &[("url", &url)])?;
        Ok(())
    }

    pub fn delete_podcast(&self, id: &str) -> Result<()> {
        self.server_media("deletePodcastChannel", &[("id", id)])?;
        Ok(())
    }

    pub fn add_station(&self, name: &str, url: &str) -> Result<()> {
        let url = media_url(&json!(url)).ok_or("Invalid station URL")?;
        self.server_media(
            "createInternetRadioStation",
            &[("name", name), ("streamUrl", &url)],
        )?;
        Ok(())
    }

    pub fn delete_station(&self, id: &str) -> Result<()> {
        self.server_media("deleteInternetRadioStation", &[("id", id)])?;
        Ok(())
    }
}

pub fn validate_taddy(user_id: &str, key: &str) -> Result<()> {
    let value = taddy(user_id, key, "query { getApiRequestsRemaining }", json!({}))?;
    value
        .get("getApiRequestsRemaining")
        .filter(|n| !n.is_null())
        .map(|_| ())
        .ok_or_else(|| "Invalid Taddy response".into())
}
