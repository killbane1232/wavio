mod endless;
mod sync;
use super::*;
use crate::backend::{Station, Stream};
use crate::queue::Repeat;

pub(super) struct Preparation {
    token: Arc<()>,
    position: Option<f64>,
    reload_playing: Option<bool>,
}

#[derive(Default)]
pub(super) enum Refresh {
    #[default]
    Idle,
    Running,
    Pending,
}

pub(super) fn public_stream(url: &str) -> Option<Stream> {
    let source = url::Url::parse(url).ok()?;
    (matches!(source.scheme(), "https" | "http")
        && source.has_host()
        && source.username().is_empty()
        && source.password().is_none())
    .then(|| Stream {
        url: source.into(),
        headers: Vec::new(),
    })
}

impl Rustio {
    pub fn refresh_downloads(&mut self) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        // Bulk downloads finish in bursts. Coalesce disk reads and apply them in order.
        if !matches!(self.download_refresh, Refresh::Idle) {
            self.download_refresh = Refresh::Pending;
            return;
        }
        self.download_refresh = Refresh::Running;
        self.jobs.run(
            Group::Browse,
            move || c.files.downloads(),
            |app, result| {
                let retry = matches!(app.download_refresh, Refresh::Pending);
                app.download_refresh = Refresh::Idle;
                match result {
                    Ok(tracks) => {
                        app.catalog.as_mut().unwrap().downloads = Arc::new(tracks);
                        if app.offline {
                            app.clear_pages();
                        } else {
                            app.invalidate(&Query::Downloads);
                        }
                    }
                    Err(e) => app.tell(e),
                }
                if retry {
                    app.refresh_downloads();
                }
            },
        );
    }

    pub fn downloaded(&self, track: &Track) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|c| c.downloads.iter().any(|t| t.id == track.id))
    }
    pub fn play_station(&mut self, s: &Station) {
        if public_stream(&s.url).is_none() {
            self.tell(self.t("home.playErrorMessage").to_owned());
            return;
        }
        let id = format!("radio:{:x}", md5::compute(s.url.as_bytes()));
        self.account.streams.insert(id.clone(), s.url.clone());
        self.play(
            vec![Track {
                id,
                title: s.name.clone(),
                artist: self.t("home.tabs.radio").into(),
                ..Default::default()
            }],
            0,
            None,
            Some(false),
        );
    }

    pub fn play_selection(
        &mut self,
        tracks: &[Track],
        index: usize,
        source: Option<String>,
        shuffle: Option<bool>,
    ) {
        // A tap in a large local collection must never copy the whole library.
        let range = crate::queue::window(tracks.len(), index);
        let start = range.start;
        self.play(tracks[range].to_vec(), index - start, source, shuffle);
    }

    pub fn play(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
        shuffle: Option<bool>,
    ) {
        self.save_podcast_progress(false);
        self.account.queue.play_from(tracks, index, source, shuffle);
        self.sync_player(false);
    }

    pub fn play_at(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
        seconds: f64,
    ) {
        self.save_podcast_progress(false);
        self.account
            .queue
            .play_from(tracks, index, source, Some(false));
        self.sync_at(false, Some(seconds));
    }

    pub fn apply_sound(&mut self) {
        if !self.prefs.sound.endless {
            self.sound_state.endless = Default::default();
        }
        if self.loaded
            && let Some(track) = self.account.queue.current()
        {
            self.audio.set_sound(&self.prefs.sound, track);
            // EQ is live. Only regenerate the following items when the stream or
            // their per-track volume changes, preserving the active source.
            let profile = self
                .prefs
                .sound
                .stream(crate::platform::network().cellular());
            let volume = (self.prefs.sound.gain.clone(), self.prefs.sound.preamp);
            if self.sound_state.profile.as_ref() != Some(&profile)
                || self.sound_state.volume_profile.as_ref() != Some(&volume)
            {
                self.sync_at(true, None);
            }
        }
        self.sync_tick();
    }

    pub fn sync_player(&mut self, preserve: bool) {
        self.sync_at(preserve, None);
    }

    fn sync_at(&mut self, preserve: bool, at: Option<f64>) {
        self.note_queue_edit(
            if preserve {
                self.status.position
            } else {
                at.unwrap_or(0.)
            },
            !preserve,
        );
        if !preserve {
            self.sound_state.endless = Default::default();
        }
        self.prepare(preserve, at, None);
    }

    // A transcode seek swaps the source while preserving the original play event,
    // the scrobble threshold and the user's paused state.
    fn prepare(&mut self, preserve: bool, at: Option<f64>, reload_playing: Option<bool>) {
        self.persist();
        let previous = self.preparing.take();
        let q = &self.account.queue;
        let (Some(index), Some(c)) = (q.index(), self.catalog.as_ref()) else {
            self.audio.stop();
            self.loaded = false;
            self.status = Default::default();
            self.sound_state.sources.clear();
            return;
        };
        if preserve && !self.loaded && previous.is_none() {
            return;
        }
        let reload_playing = reload_playing.or_else(|| {
            if preserve {
                previous.as_ref().and_then(|load| load.reload_playing)
            } else {
                None
            }
        });
        let position = if preserve {
            previous.and_then(|load| load.position)
        } else {
            at.or_else(|| self.resume_position(&q.tracks()[index]))
        };
        let preserve = preserve && self.loaded;
        if !preserve {
            if self.loaded {
                self.audio.pause();
            }
            self.loaded = false;
            self.status = Default::default();
            if reload_playing.is_none() {
                self.started = false;
                self.scrobbled = false;
            }
        }
        let tracks: Vec<_> = q
            .tracks()
            .iter()
            .map(|track| (track.clone(), self.account.streams.get(&track.id).cloned()))
            .collect();
        let c = c.clone();
        let repeat = q.repeat;
        let token = Arc::new(());
        let pending = Arc::downgrade(&token);
        self.preparing = Some(Preparation {
            token,
            position,
            reload_playing,
        });
        let sound = self.prefs.sound.clone();
        let network = crate::platform::network();
        let (format, bitrate) = sound.stream(network.cellular());
        self.sound_state.profile = Some((format.clone(), bitrate));
        self.sound_state.volume_profile = Some((sound.gain.clone(), sound.preamp));
        let prefer_stream = self.prefs.downloads.prefer_stream
            && !self.offline
            && network.wifi()
            && c.client
                .as_ref()
                .is_some_and(|s| s.kind() != backend::ServerType::Jellyfin);
        let cache = self.prefs.downloads.cache;
        let offline = self.offline || !network.online();
        // Disk checks, path canonicalization and URL signing can involve a thousand
        // items. A newer selection or a logout cancels the old batch between items.
        self.jobs.run(
            Group::Playback,
            move || {
                let mut items = Vec::with_capacity(tracks.len());
                for (track, direct) in tracks {
                    if pending.strong_count() == 0 {
                        return None;
                    }
                    let mut transcode = false;
                    use crate::offline::CachePolicy;
                    let policy = if !cache {
                        CachePolicy::Disabled
                    } else if offline {
                        CachePolicy::Offline
                    } else {
                        CachePolicy::Quality(&format, bitrate)
                    };
                    let original = (format == "raw" || format == track.suffix)
                        && (bitrate == 0 || track.bitrate > 0 && track.bitrate <= bitrate);
                    let stream = c
                        .files
                        .playable_stream(
                            &track,
                            prefer_stream && original && !track.imported(),
                            policy,
                        )
                        .or_else(|| match direct {
                            Some(url) => public_stream(&url),
                            None if track.imported() => None,
                            None => c.client.as_ref().map(|s| {
                                transcode =
                                    crate::sound::transcodes(s.kind(), &track, &format, bitrate);
                                s.stream_as(&track.id, &format, bitrate)
                            }),
                        });
                    items.push(audio::Item {
                        stream: stream.unwrap_or_default(),
                        volume: sound.volume(&track),
                        track,
                        transcode,
                        offset: 0,
                    });
                }
                Some((pending, items, format, bitrate))
            },
            move |app, result| {
                let Some((pending, mut items, format, bitrate)) = result else {
                    return;
                };
                let Some(current) = &app.preparing else {
                    return;
                };
                if !pending.ptr_eq(&Arc::downgrade(&current.token)) {
                    return;
                }
                let position = current.position;
                app.preparing = None;
                if items[index].stream.url.is_empty() {
                    app.audio.stop();
                    app.loaded = false;
                    app.status = Default::default();
                    app.tell(app.t("player.notices.sourceUnavailable").to_owned());
                    return;
                }
                let one = repeat == Repeat::One;
                let all = repeat == Repeat::All;
                if !preserve
                    && items[index].transcode
                    && let Some(seconds) = position.filter(|&s| s >= 1.)
                    && let Some(client) = app.client()
                {
                    items[index].offset = seconds as u64;
                    items[index].stream = client.stream_with(
                        &items[index].track.id,
                        &format,
                        Some(bitrate),
                        seconds as u64,
                    );
                }
                let mut sources: Vec<_> = items
                    .iter()
                    .map(|item| (item.transcode, item.offset))
                    .collect();
                if preserve {
                    sources[index] = app.sound_state.active;
                }
                app.sound_state.active = sources[index];
                app.sound_state.sources = sources;
                if preserve {
                    app.audio.update_queue(items, index, one, all);
                } else {
                    app.loaded = true;
                    app.audio.set_queue(items, index, one, all);
                    app.audio.set_speed(app.speed);
                    if let Some(track) = app.account.queue.current() {
                        app.audio.set_sound(&app.prefs.sound, track);
                    }
                    if !app.sound_state.active.0
                        && let Some(start) = position.filter(|&s| s > 0.)
                    {
                        app.audio.seek(start);
                    }
                    if reload_playing == Some(false) {
                        app.audio.pause();
                    }
                }
            },
        );
    }

    pub fn starting(&self) -> bool {
        self.preparing.is_some() && !self.loaded
    }

    pub fn seek(&mut self, position: f64) {
        if !position.is_finite() {
            return;
        }
        let position = position.max(0.);
        self.sound_state.endless.waiting = false;
        self.note_queue_edit(position, true);
        if self.loaded {
            if self.sound_state.active.0 {
                self.prepare(false, Some(position), Some(self.status.playing));
            } else {
                self.audio.seek(position);
            }
        } else if let Some(pending) = &mut self.preparing {
            pending.position = Some(position);
        } else {
            self.sound_state.sync.resume = Some(position);
            self.status.position = position;
        }
    }

    pub fn seek_bookmark(&mut self, seconds: f64) {
        self.seek(seconds);
        if let Some(pending) = &mut self.preparing {
            pending.reload_playing = Some(true);
        } else {
            self.audio.resume();
        }
    }

    pub fn toggle_play(&mut self) {
        self.sound_state.endless.waiting = false;
        if self.starting() {
            self.preparing = None;
            self.audio.stop();
        } else if !self.loaded {
            let resume = self.sound_state.sync.resume.take();
            self.sync_at(false, resume);
        } else if self.status.playing {
            self.audio.pause();
            self.note_queue_edit(self.status.position, true);
            self.persist();
        } else {
            self.audio.resume();
        }
    }
    pub fn skip(&mut self, forward: bool) {
        self.save_podcast_progress(false);
        if !forward
            && (self.status.position > 3.0
                || self.account.queue.index() == Some(0)
                    && self.account.queue.repeat == Repeat::Off)
        {
            self.seek(0.0);
            return;
        }
        let q = &mut self.account.queue;
        let repeat = q.repeat;
        if repeat == Repeat::One {
            q.repeat = Repeat::All;
        }
        let moved = if forward { q.advance() } else { q.previous() };
        q.repeat = repeat;
        if !moved && forward {
            q.select(q.tracks().len().saturating_sub(1));
            self.preparing = None;
            self.audio.pause();
            self.status.playing = false;
            self.seek(0.0);
            return;
        }
        self.sync_player(false);
    }
    pub fn duration(&self) -> f64 {
        if self.status.duration > 0.0 {
            self.status.duration
        } else {
            self.account
                .queue
                .current()
                .map_or(0.0, |t| t.duration as f64)
        }
    }
    fn report(&mut self, id: String, submission: bool) {
        if self.prefs.scrobble
            && !id.starts_with("rustio-import:")
            && !self.account.queue.current().is_some_and(|t| t.spoken())
            && !self.account.streams.contains_key(&id)
            && let Some(c) = self.client().cloned()
        {
            let at = self.status.position as u64;
            if self.offline {
                if submission {
                    self.enqueue_scrobble(id, at);
                }
                return;
            }
            self.jobs.run(
                Group::Browse,
                move || c.scrobble_at(&id, submission, at),
                |_, _| {},
            );
        }
    }
    pub(super) fn poll_player(&mut self) {
        self.sync_tick();
        if !self.loaded || self.preparing.is_some() {
            return;
        }
        if self.timer.is_some_and(|due| Instant::now() >= due) {
            self.timer = None;
        }
        let mut status = self.audio.poll();
        let mut ended = false;
        for event in status.events.drain(..) {
            match event {
                audio::Event::Selected(index) => {
                    if self.account.queue.index() != Some(index)
                        && index < self.account.queue.tracks().len()
                    {
                        self.save_podcast_progress(false);
                        self.account.queue.select(index);
                        self.sound_state.active = self
                            .sound_state
                            .sources
                            .get(index)
                            .copied()
                            .unwrap_or_default();
                        self.note_queue_edit(status.position, false);
                        if let Some(item) = self.account.queue.current()
                            && let Some(start) = self.resume_position(item)
                            && status.position < 2.
                        {
                            self.status.playing = status.playing;
                            self.seek(start);
                        }
                        self.started = false;
                        self.scrobbled = false;
                        self.persist();
                    }
                }
                audio::Event::Ended => {
                    ended = true;
                    self.save_podcast_progress(true);
                    self.started = false;
                    self.scrobbled = false;
                }
                audio::Event::Error(message) => {
                    self.loaded = false;
                    self.tell(message);
                }
            }
        }
        if self.sound_state.active.0 {
            status.position += self.sound_state.active.1 as f64;
            if let Some(track) = self.account.queue.current()
                && track.duration > 0
            {
                status.duration = track.duration as f64;
            } else if status.duration > 0. {
                status.duration += self.sound_state.active.1 as f64;
            }
        }
        self.status = status;
        if self.status.playing || ended {
            self.extend_if_needed(ended);
        }
        if self.client().is_some()
            && self
                .sound_state
                .next_network_check
                .is_none_or(|t| t <= Instant::now())
        {
            self.sound_state.next_network_check = Some(Instant::now() + Duration::from_secs(3));
            let profile = self
                .prefs
                .sound
                .stream(crate::platform::network().cellular());
            if self.sound_state.profile.as_ref() != Some(&profile) {
                self.sync_at(true, None);
            }
        }
        if self.started {
            self.save_podcast_progress(false);
        }
        if self.status.playing
            && let Some(track) = self.account.queue.current().cloned()
        {
            if !self.started {
                self.started = true;
                self.report(track.id.clone(), false);
                self.account.record(track.clone());
                self.invalidate(&Query::History);
                self.persist();
            }
            let duration = self.duration();
            if !self.scrobbled
                && duration > 0.0
                && self.status.position >= (duration / 2.0).min(240.0)
            {
                self.scrobbled = true;
                self.report(track.id, true);
            }
        }
    }

    pub fn starred(&self, kind: ItemKind, id: &str, initial: bool) -> bool {
        if self.client().is_none() {
            return self.account.starred(kind, id);
        }
        let initial = self
            .favorites
            .get(&(kind, id.into()))
            .copied()
            .unwrap_or(initial);
        self.account.cached_starred(kind, id, initial)
    }

    pub fn star(&mut self, kind: ItemKind, id: String, initial: bool) {
        if self.client().is_some() && !id.starts_with("rustio-import:") && self.offline {
            self.enqueue_star(kind, id, initial);
            return;
        }
        let value = !self.starred(kind, &id, initial);
        let request_id = id.clone();
        let change = move |app: &mut Rustio, result: Result<(), String>| {
            if let Err(e) = result {
                app.tell(e);
                return;
            }
            if kind == ItemKind::Track {
                app.account.queue.set_starred(&id, value);
            }
            let remote = app.client().is_some() && !id.starts_with("rustio-import:");
            app.account.set_starred(kind, id.clone(), value, remote);
            if remote {
                app.favorites.insert((kind, id), value);
            }
            app.invalidate(&Query::Favorites);
            if app.account.offline.albums || app.account.offline.songs {
                app.resync_downloads();
            }
            if kind == ItemKind::Album {
                app.invalidate(&Query::Albums(backend::AlbumOrder::Starred));
            }
            if kind == ItemKind::Track {
                app.invalidate(&Query::Downloads);
            }
            app.persist();
        };
        if let Some(client) = self
            .client()
            .filter(|_| !request_id.starts_with("rustio-import:"))
            .cloned()
        {
            self.jobs.run(
                Group::Browse,
                move || client.star(kind, &request_id, value),
                change,
            );
        } else {
            change(self, Ok(()));
        }
    }
}
