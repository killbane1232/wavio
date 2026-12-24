use crate::{
    app::{Page, Rustio},
    backend::{ItemKind, Track},
    worker::Group,
};
use serde::{Deserialize, Serialize};
use std::io::Read;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Panel {
    Queue,
    Lyrics,
    Mini,
    Notification,
    ClearWaves,
    Bitrate,
    CellularBitrate,
    Format,
    CellularFormat,
    ReplayGain,
    #[cfg(target_os = "macos")]
    Equalizer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    #[default]
    None,
    Cast,
    Favorite,
    Shuffle,
    Repeat,
    SkipPrevious,
    SkipNext,
    SeekBackward,
    SeekForward,
}
impl Button {
    pub const MEDIA: [Self; 6] = [
        Self::None,
        Self::SeekBackward,
        Self::SeekForward,
        Self::Favorite,
        Self::Shuffle,
        Self::Repeat,
    ];
    pub const MINI: [Self; 9] = [
        Self::None,
        Self::Cast,
        Self::Favorite,
        Self::Shuffle,
        Self::Repeat,
        Self::SkipPrevious,
        Self::SkipNext,
        Self::SeekBackward,
        Self::SeekForward,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Cast => "cast",
            Self::Favorite => "favorite",
            Self::Shuffle => "shuffle",
            Self::Repeat => "repeat",
            Self::SkipPrevious => "skipPrevious",
            Self::SkipNext => "skipNext",
            Self::SeekBackward => "seekBackward",
            Self::SeekForward => "seekForward",
        }
    }
    pub fn available(self, t: &Track, radio: bool) -> bool {
        if radio {
            return self == Self::Cast;
        }
        self != Self::None
            && !(t.spoken() && matches!(self, Self::Shuffle | Self::Repeat | Self::Favorite))
    }
    pub fn set(slots: &mut [Self; 2], index: usize, button: Self) {
        if button != Self::None && slots[1 - index] == button {
            slots.swap(0, 1)
        } else {
            slots[index] = button
        }
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct Preferences {
    pub rating: bool,
    pub source: String,
    pub keep_on: bool,
    pub karaoke: bool,
    pub waveform: bool,
    pub mini: [Button; 2],
    pub media: [Button; 2],
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            rating: false,
            source: "server".into(),
            keep_on: false,
            karaoke: false,
            waveform: false,
            mini: [Button::Cast, Button::Favorite],
            media: [Button::SeekBackward, Button::SeekForward],
        }
    }
}

#[derive(Default)]
pub struct State {
    pub lines: Option<std::sync::Arc<Vec<crate::lyrics::Line>>>,
    awake: bool,
    pub lyric_request: u64,
    #[cfg(target_os = "android")]
    buttons: Option<[Button; 2]>,
}
impl Drop for State {
    fn drop(&mut self) {
        if self.awake {
            crate::platform::awake(false)
        }
    }
}
impl Rustio {
    pub fn is_radio(&self, t: &Track) -> bool {
        !t.spoken() && self.account.streams.contains_key(&t.id)
    }
    pub fn player_button(&mut self, button: Button, track: &Track) {
        match button {
            Button::Favorite => self.star(ItemKind::Track, track.id.clone(), track.starred),
            Button::Shuffle => {
                self.account.queue.set_shuffle(!self.account.queue.shuffle);
                self.sync_player(true);
            }
            Button::Repeat => {
                self.account.queue.cycle_repeat();
                self.sync_player(true);
            }
            Button::SkipNext | Button::SkipPrevious => self.skip(button == Button::SkipNext),
            Button::SeekBackward | Button::SeekForward => {
                let seconds = match (track.spoken(), button == Button::SeekForward) {
                    (true, true) => 30.,
                    (true, false) => -15.,
                    (false, true) => 10.,
                    (false, false) => -10.,
                };
                let position = (self.status.position + seconds).max(0.);
                self.seek(if self.duration() > 0. {
                    position.min(self.duration())
                } else {
                    position
                });
            }
            _ => {}
        }
    }
    pub fn player_tick(&mut self) {
        let awake = self.prefs.player.keep_on
            && *self.nav.page() == Page::Lyrics
            && self.account.queue.current().is_some()
            && self.ctx.input(|i| i.focused);
        if awake != self.player_ui.awake {
            crate::platform::awake(awake);
            self.player_ui.awake = awake;
        }
        #[cfg(target_os = "android")]
        self.android_controls();
        self.wave_tick();
    }
    #[cfg(target_os = "android")]
    fn android_controls(&mut self) {
        let mut buttons = self.prefs.player.media;
        for b in &mut buttons {
            if !Button::MEDIA.contains(b)
                || self
                    .account
                    .queue
                    .current()
                    .is_some_and(|t| !b.available(t, self.is_radio(t)))
            {
                *b = Button::None
            }
        }
        if self.player_ui.buttons != Some(buttons) {
            crate::platform::set_buttons(buttons[0].key(), buttons[1].key());
            self.player_ui.buttons = Some(buttons);
        }
        while let Some(action) = crate::platform::next_action() {
            let Some(t) = self.account.queue.current().cloned() else {
                continue;
            };
            let Some((kind, id)) = action.split_once('\n') else {
                continue;
            };
            if id != t.id {
                continue;
            }
            if let Some(position) = kind
                .strip_prefix("seek:")
                .and_then(|s| s.parse::<u64>().ok())
            {
                self.seek(position as f64 / 1000.);
            } else if let Some(b) = buttons.iter().find(|b| b.key() == kind)
                && b.available(&t, self.is_radio(&t))
            {
                self.player_button(*b, &t);
            }
        }
    }

    pub fn clear_lyrics(&mut self) {
        self.player_ui.lines = None;
        self.player_ui.lyric_request += 1;
        self.lyrics = None;
    }
    pub fn fetch_lyrics(&mut self, track: &Track) {
        if self.lyrics.as_ref().is_some_and(|(id, _)| id == &track.id) {
            return;
        }
        let Some(c) = self.catalog.clone() else {
            return;
        };
        let track = track.clone();
        let id = track.id.clone();
        let lookup = !self.offline && !self.account.streams.contains_key(&id);
        let source = self.prefs.player.source.clone();
        self.player_ui.lines = None;
        self.player_ui.lyric_request += 1;
        let version = self.player_ui.lyric_request;
        self.lyrics = Some((id.clone(), None));
        self.jobs.run(
            Group::Browse,
            move || {
                if source == "off" {
                    return String::new();
                }
                c.files
                    .lyrics(&track)
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        if lookup {
                            c.client?
                                .lyrics(&track)
                                .ok()
                                .filter(|s| !s.trim().is_empty())
                        } else {
                            None
                        }
                    })
                    .or_else(|| {
                        if lookup && source == "all" {
                            lrclib(&track)
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default()
            },
            move |app, text| {
                if app.player_ui.lyric_request == version
                    && app.lyrics.as_ref().is_some_and(|(key, _)| key == &id)
                {
                    app.lyrics = Some((id, Some(text)));
                }
            },
        );
    }
}

// Use a separate client: no server headers, credentials, or file paths cross origins.
fn lrclib(track: &Track) -> Option<String> {
    if track.title.is_empty() || track.artist.is_empty() {
        return None;
    }
    let http = reqwest::blocking::Client::builder()
        .user_agent(format!(
            "Rustio/{} (https://github.com/{})",
            crate::release::VERSION,
            crate::release::REPOSITORY
        ))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .ok()?;
    let mut request = http
        .get("https://lrclib.net/api/get")
        .header("Lrclib-Client", "Rustio")
        .query(&[("track_name", &track.title), ("artist_name", &track.artist)]);
    if !track.album.is_empty() {
        request = request.query(&[("album_name", &track.album)])
    }
    if track.duration > 0 {
        request = request.query(&[("duration", track.duration)])
    }
    let response = request.send().ok()?.error_for_status().ok()?;
    let json: serde_json::Value = serde_json::from_reader(response.take(1 << 20)).ok()?;
    ["syncedLyrics", "plainLyrics"].iter().find_map(|k| {
        json[k]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn button_selection_is_exclusive_and_content_aware() {
        let mut pair = Preferences::default().mini;
        Button::set(&mut pair, 0, Button::Favorite);
        assert_eq!(pair, [Button::Favorite, Button::Cast]);
        Button::set(&mut pair, 0, Button::None);
        Button::set(&mut pair, 1, Button::None);
        assert_eq!(pair, [Button::None; 2]);
        let track = Track {
            podcast: true,
            ..Default::default()
        };
        assert!(!Button::Repeat.available(&track, false));
        assert!(!Button::Favorite.available(&track, false));
        let book = Track {
            audiobook: true,
            ..Default::default()
        };
        assert!(!Button::Favorite.available(&book, false));
        assert!(!Button::Shuffle.available(&book, false));
        assert!(Button::SeekForward.available(&book, false));
        assert!(Button::SkipNext.available(&track, false));
        assert!(Button::Cast.available(&track, true));
        assert!(!Button::SeekForward.available(&track, true));
    }
}
