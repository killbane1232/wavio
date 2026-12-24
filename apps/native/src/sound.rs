use crate::backend::{ServerType, Track};
use lofty::{prelude::ItemKey, tag::Tag};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "macos")]
pub const BANDS: [u32; 5] = [60, 230, 910, 3600, 14000];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(from = "serde_json::Value")]
pub struct Sound {
    pub endless: bool,
    pub queue_sync: String,
    pub bitrate: u32,
    pub cellular_bitrate: u32,
    pub format: String,
    pub cellular_format: String,
    pub gain: String,
    pub preamp: i8,
    pub eq: [i8; 5],
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            endless: false,
            queue_sync: "off".into(),
            bitrate: 0,
            cellular_bitrate: 0,
            format: "raw".into(),
            cellular_format: "same".into(),
            gain: "off".into(),
            preamp: 0,
            eq: [0; 5],
        }
    }
}

// Read each field independently. One invalid or obsolete setting must not
// prevent the rest of the profile (including server selection) from loading.
impl From<serde_json::Value> for Sound {
    fn from(value: serde_json::Value) -> Self {
        let choice = |name: &str, allowed: &[&str]| {
            value[name]
                .as_str()
                .filter(|v| allowed.contains(v))
                .unwrap_or(allowed[0])
                .to_owned()
        };
        let bitrate = |name: &str| match value[name].as_u64() {
            Some(n @ (64 | 96 | 128 | 192 | 256 | 320)) => n as u32,
            _ => 0,
        };
        Self {
            endless: value["endless"].as_bool().unwrap_or_default(),
            queue_sync: choice("queue_sync", &["off", "server", "local"]),
            bitrate: bitrate("bitrate"),
            cellular_bitrate: bitrate("cellular_bitrate"),
            format: choice("format", &["raw", "mp3", "aac", "flac", "opus"]),
            cellular_format: choice(
                "cellular_format",
                &["same", "raw", "mp3", "aac", "flac", "opus"],
            ),
            gain: choice("gain", &["off", "track", "album"]),
            preamp: value["preamp"].as_i64().unwrap_or_default().clamp(-15, 15) as i8,
            eq: std::array::from_fn(|i| {
                value["eq"][i].as_i64().unwrap_or_default().clamp(-12, 12) as i8
            }),
        }
    }
}

impl Sound {
    // The global bitrate remains a ceiling on cellular networks. Zero means no limit.
    pub fn stream(&self, cellular: bool) -> (String, u32) {
        let format = if cellular && self.cellular_format != "same" {
            &self.cellular_format
        } else {
            &self.format
        };
        let format = match format.as_str() {
            "mp3" | "flac" | "aac" | "opus" => format.to_owned(),
            _ => "raw".to_owned(),
        };
        let bitrate = match (self.bitrate, self.cellular_bitrate) {
            (global, _) if !cellular => global,
            (global, 0) => global,
            (0, mobile) => mobile,
            (global, mobile) => global.min(mobile),
        };
        (format, bitrate)
    }

    pub fn volume(&self, track: &Track) -> f32 {
        if track.spoken() || track.id.starts_with("radio:") {
            return 1.;
        }
        let rg = &track.replay_gain;
        let (gain, peak) = match self.gain.as_str() {
            "track" => (rg.track, rg.track_peak),
            "album" => (rg.album, rg.album_peak),
            _ => return 1.,
        };
        let gain = gain.or(rg.fallback).unwrap_or_default() as f32 / 1000.;
        let db = gain + f32::from(self.preamp.clamp(-15, 15)) - rg.base as f32 / 1000.;
        let ceiling = 1_000_000.0 / peak.max(1_000_000) as f32;
        10_f32.powf(db / 20.).min(ceiling)
    }
}

// Store finite, comparable tag values in milli-dB and millionths of full scale.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplayGain {
    track: Option<i32>,
    album: Option<i32>,
    track_peak: u32,
    album_peak: u32,
    base: i32,
    fallback: Option<i32>,
}

fn parse(value: &str) -> Option<f64> {
    value
        .split_whitespace()
        .next()?
        .parse()
        .ok()
        .filter(|x: &f64| x.is_finite())
}

fn gain(value: Option<f64>) -> Option<i32> {
    value.map(|g| (g * 1000.).round() as i32)
}

fn peak(value: Option<f64>) -> u32 {
    (value.unwrap_or_default() * 1_000_000.).round() as u32
}

impl ReplayGain {
    pub fn empty(&self) -> bool {
        *self == Self::default()
    }
    pub fn server(tags: &serde_json::Value) -> Self {
        let number = |name: &str| tags[name].as_f64().or_else(|| parse(tags[name].as_str()?));
        Self {
            track: gain(number("trackGain")),
            album: gain(number("albumGain")),
            track_peak: peak(number("trackPeak")),
            album_peak: peak(number("albumPeak")),
            base: gain(number("baseGain")).unwrap_or_default(),
            fallback: gain(number("fallbackGain")),
        }
    }

    pub fn tags(tag: &Tag) -> Self {
        let number = |key| parse(tag.get_string(&key)?);
        Self {
            track: gain(number(ItemKey::ReplayGainTrackGain)),
            album: gain(number(ItemKey::ReplayGainAlbumGain)),
            track_peak: peak(number(ItemKey::ReplayGainTrackPeak)),
            album_peak: peak(number(ItemKey::ReplayGainAlbumPeak)),
            ..Default::default()
        }
    }
}

pub fn transcodes(server: ServerType, track: &Track, format: &str, cap: u32) -> bool {
    if cap != 0 && track.bitrate > cap {
        return true;
    }
    let ext = track.suffix.to_ascii_lowercase();
    if server != ServerType::Jellyfin {
        return format != "raw" && format != ext;
    }
    let mp4 = matches!(
        ext.as_str(),
        "m4a" | "mov" | "mp4" | "m4b" | "3gp" | "3g2" | "mj2"
    );
    let aac = ext == "aac" || (mp4 && track.codec == "aac");
    match format {
        "raw" => {
            !(matches!(ext.as_str(), "mp3" | "flac" | "ogg" | "opus" | "wav")
                || aac
                || (mp4 && track.codec == "alac"))
        }
        "aac" => !aac,
        "opus" => !matches!(ext.as_str(), "ogg" | "opus"),
        _ => format != ext,
    }
}

// Per-account clock. An unsent edit made offline must survive a cold start.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ledger {
    pub changed_ms: u64,
    pub synced_ms: u64,
    pub position_ms: u64,
}

impl Ledger {
    pub fn mark(&mut self, position: f64) {
        self.position_ms = (position.max(0.) * 1000.).round() as u64;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        self.changed_ms = (now.as_millis() as u64).max(self.changed_ms.saturating_add(1));
    }

    pub fn pending(&self) -> bool {
        self.changed_ms > self.synced_ms
    }
    pub fn prefer_local(&self, server_ms: Option<u64>) -> bool {
        self.pending() && server_ms.is_none_or(|stamp| stamp < self.changed_ms)
    }
}

#[derive(Default)]
pub struct State {
    pub profile: Option<(String, u32)>,
    pub volume_profile: Option<(String, i8)>,
    pub next_network_check: Option<Instant>,
    pub active: (bool, u64),
    pub sources: Vec<(bool, u64)>,
    pub sync: QueueSync,
    pub endless: Endless,
}

#[derive(Default)]
pub struct Endless {
    pub token: std::sync::Arc<()>,
    pub seed: Option<String>,
    pub waiting: bool,
    pub fetching: bool,
}

#[derive(Default)]
pub struct QueueSync {
    pub generation: u64,
    pub policy: String,
    pub restoring: bool,
    pub started: bool,
    pub sending: bool,
    pub retry: Duration,
    pub due: Option<Instant>,
    pub last_save: Option<Instant>,
    pub signature: Option<u64>,
    pub resume: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn cellular_settings_can_only_reduce_the_global_limit() {
        let mut s = Sound::default();
        assert_eq!(s.stream(true), ("raw".to_owned(), 0));
        s.cellular_format = "opus".into();
        s.cellular_bitrate = 128;
        assert_eq!(s.stream(false), ("raw".to_owned(), 0));
        assert_eq!(s.stream(true), ("opus".to_owned(), 128));
        s.bitrate = 96;
        assert_eq!(s.stream(true), ("opus".to_owned(), 96));
        s.cellular_bitrate = 0;
        assert_eq!(s.stream(true), ("opus".to_owned(), 96));
        let restored: Sound = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(restored, s);
    }

    #[test]
    fn obsolete_sound_values_do_not_erase_the_profile() {
        let settings: crate::storage::Preferences = serde_json::from_value(json!({
            "language": "ru",
            "sound": {
                "endless": true, "queue_sync": "enabled", "format":"bad",
                "cellular_format":null,"bitrate":12345, "preamp":-1000, "eq":[99,"?", -54]
            }
        }))
        .unwrap();
        assert_eq!(settings.language, "ru");
        assert_eq!(
            settings.sound,
            Sound {
                endless: true,
                preamp: -15,
                eq: [12, 0, -12, 0, 0],
                ..Default::default()
            }
        );
    }

    #[test]
    fn replay_gain_tracks_albums_peaks_base_and_preamp() {
        let tags = json!({"trackGain":"-8.00 dB","baseGain":-2,"albumGain":1.5,"albumPeak":2.5});
        let mut track = Track {
            replay_gain: ReplayGain::server(&tags),
            ..Default::default()
        };
        let mut s = Sound::default();
        assert_eq!(s.volume(&track), 1.);
        s.gain = "track".into();
        assert!((s.volume(&track) - 0.501187).abs() < 0.00001);
        s.gain = "album".into();
        assert_eq!(s.volume(&track), 0.4);
        track.replay_gain = ReplayGain::server(&json!({"fallbackGain": -9}));
        s.preamp = 3;
        assert!((s.volume(&track) - 0.501187).abs() < 0.00001);
        s.preamp = 15;
        assert_eq!(s.volume(&track), 1.);
        track.replay_gain = Default::default();
        s.preamp = -6;
        assert!((s.volume(&track) - 0.501187).abs() < 0.00001);
    }

    #[test]
    fn file_tags_ignore_invalid_peaks_and_parse_db_strings() {
        let mut tag = Tag::new(lofty::tag::TagType::VorbisComments);
        tag.insert_text(ItemKey::ReplayGainTrackGain, "-3.12 dB".into());
        tag.insert_text(ItemKey::ReplayGainTrackPeak, "NaN".into());
        let gain = ReplayGain::tags(&tag);
        assert_eq!(gain.track, Some(-3120));
        assert_eq!(gain.track_peak, 0);
    }

    #[test]
    fn predict_seek_strategy_from_track_and_server() {
        let track = Track {
            suffix: "m4a".into(),
            codec: "alac".into(),
            bitrate: 999,
            ..Default::default()
        };
        assert!(!transcodes(ServerType::Jellyfin, &track, "raw", 0));
        assert!(transcodes(ServerType::Jellyfin, &track, "aac", 0));
        assert!(transcodes(ServerType::Jellyfin, &track, "raw", 320));
        assert!(!transcodes(ServerType::Navidrome, &track, "raw", 0));
        assert!(transcodes(ServerType::OpenSubsonic, &track, "mp3", 0));
    }

    #[test]
    fn pending_offline_edits_beat_only_older_remote_queues() {
        let mut ledger = Ledger::default();
        ledger.mark(13.875);
        assert_eq!(ledger.position_ms, 13875);
        assert!(ledger.prefer_local(Some(ledger.changed_ms - 1)));
        assert!(!ledger.prefer_local(Some(ledger.changed_ms + 1)));
        let old = ledger.changed_ms;
        ledger.mark(15.);
        ledger.synced_ms = old;
        assert!(ledger.pending());
        ledger.synced_ms = ledger.changed_ms;
        assert!(!ledger.prefer_local(Some(0)));
    }
}
