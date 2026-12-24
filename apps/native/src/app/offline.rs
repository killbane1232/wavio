use super::playback::public_stream;
use super::*;
use crate::library::DownloadError;
use crate::offline::{self, CachePolicy, Change, Owner, Task};
use crate::platform;
use crate::storage::LocalPlaylist;
use std::sync::Weak;

fn download_failure(strings: &Strings, title: &str, error: DownloadError) -> String {
    let reason = match error {
        DownloadError::Document { kind, code } => {
            let detail = match code.and_then(|n| strings.subsonic_error(n)) {
                Some(reason) => reason,
                None if kind == "HTML" => strings.t("localIndexing.errors.notSupported"),
                None => strings.t("tracks.downloadErrorMessage"),
            };
            let code = code.map(|n| format!(" · Subsonic {n}")).unwrap_or_default();
            format!("{detail}\nHTTP 200 · {kind}{code}")
        }
        DownloadError::Other(message) if message == "Storage full" => strings
            .t("settings.offlineSettings.extendedOfflinePausedDisk")
            .to_owned(),
        DownloadError::Other(message) => message,
    };
    if title.is_empty() {
        return reason;
    }
    format!("{title}\n{reason}")
}

fn transfer(
    c: &Catalog,
    track: Track,
    direct: Option<String>,
    quality: (String, u32),
    wifi_only: bool,
    owner: Owner,
    token: Weak<()>,
) -> Result<(), DownloadError> {
    let valid = || token.strong_count() > 0 && (!wifi_only || platform::network().wifi());
    if !valid() {
        return Err("Cancelled".into());
    }
    let (format, bitrate) = quality;
    let stream = if let Some(url) = direct {
        public_stream(&url)
    } else if let Some(client) = &c.client {
        Some(client.download_as(&track.id, &format, bitrate))
    } else {
        c.files.stream(&track)
    }
    .ok_or("Stream unavailable")?;
    let art = track.cover.as_ref().and_then(|id| {
        c.files.cover(id).or_else(|| {
            if let Some(url) = id.strip_prefix("taddy-cover:") {
                super::images::external(url)
            } else {
                c.client.as_ref()?.cover(id, 600).ok()
            }
        })
    });
    c.files
        .download(track, &stream, art.as_deref(), owner, format, valid)
}

impl Rustio {
    pub(super) fn init_offline(&mut self) {
        self.transfers = Default::default();
        self.configure_downloads();
        self.transfers.force = self.account.offline.cleanup;
        self.trim_prefetch(false);
        self.downloading
            .extend(self.account.offline.queued.iter().map(|t| t.id.clone()));
    }

    pub fn configure_downloads(&mut self) {
        if let Some(c) = &mut self.catalog {
            c.files.configure_folders(&self.root, &self.prefs.downloads);
        }
    }

    pub(super) fn should_sign_out(&self) -> bool {
        self.prefs.downloads.auto_sign_out && platform::internet_available()
    }

    pub fn resync_downloads(&mut self) {
        self.transfers.generation = Default::default();
        self.transfers.plan.clear();
        self.transfers.total = 0;
        self.transfers.force = true;
        self.transfers.next_sync = None;
        self.transfers.clear_retry();
    }

    pub fn download_collection(&mut self, tracks: &[Track]) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        let saved: HashSet<_> = c.downloads.iter().map(|t| t.id.as_str()).collect();
        let mut promote = Vec::new();
        for t in tracks {
            if saved.contains(t.id.as_str()) {
                promote.push(t.id.clone());
            } else {
                self.download(t.clone(), false);
            }
        }
        if !promote.is_empty() {
            self.jobs.run(
                Group::Transfers,
                move || {
                    for id in promote {
                        c.files.reassign(&id, Owner::User)?;
                    }
                    Ok::<_, String>(())
                },
                |app, result| {
                    if let Err(e) = result {
                        app.tell(e);
                    }
                },
            );
        }
    }

    pub fn download(&mut self, track: Track, remove: bool) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        if !self.downloading.insert(track.id.clone()) {
            return;
        }
        if !remove {
            self.account.offline.excluded.remove(&track.id);
            let waiting = !self.prefs.downloads.allow_download(self.offline);
            self.account.offline.queued.push_back(track);
            if waiting {
                self.tell(
                    self.t(if self.offline {
                        "settings.offlineSettings.extendedOfflinePausedOffline"
                    } else {
                        "settings.offlineSettings.extendedOfflinePausedWifi"
                    })
                    .to_owned(),
                );
            }
            // Multiple tracks can be staged within a single UI frame.
            self.transfers.queue_dirty = true;
            return;
        }
        let id = track.id.clone();
        let title = track.title.clone();
        self.resync_downloads();
        self.jobs.run(
            Group::Transfers,
            move || c.files.release(&track.id, false),
            move |app, result| {
                app.downloading.remove(&id);
                if let Err(e) = result {
                    app.tell(e);
                    return;
                }
                if app.account.offline.enabled() {
                    app.account.offline.excluded.insert(id, title.clone());
                    app.persist();
                    app.resync_downloads();
                }
                app.refresh_downloads();
                app.tell(
                    app.t("tracks.removeOfflineDownloadSuccessMessage")
                        .replace("{{title}}", &title),
                );
            },
        );
    }

    pub(super) fn offline_tick(&mut self) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        if self.login.profile.source == Source::Local {
            return;
        }
        if self.transfers.queue_dirty {
            self.persist();
            self.transfers.queue_dirty = false;
        }
        let now = Instant::now();
        if !self.offline {
            self.replay_changes(now);
            self.prefetch(&c);
        }
        if self.transfers.active
            || matches!(self.migration.phase, crate::migration::Phase::Copying(_))
            || self.transfers.fetching
            || self.transfers.retry_at.is_some_and(|t| now < t)
        {
            return;
        }
        let allowed = self.prefs.downloads.allow_download(self.offline);
        if allowed && let Some(track) = self.account.offline.queued.front().cloned() {
            self.run_task(c, Task::Save(Box::new(track), Owner::User));
            return;
        }
        if let Some(task) = self.transfers.plan.front() {
            if allowed || !matches!(task, Task::Save(..)) {
                let task = self.transfers.plan.pop_front().unwrap();
                self.run_task(c, task);
            }
            return;
        }
        if self.account.offline.cleanup && !self.transfers.force && self.transfers.failure.is_none()
        {
            self.account.offline.cleanup = false;
            self.persist();
        }
        let rules = &self.account.offline;
        if !self.transfers.force && !rules.enabled() {
            return;
        }
        if rules.enabled() && (!allowed || !rules.pending.is_empty()) {
            return;
        }
        if self.transfers.next_sync.is_some_and(|t| now < t) {
            return;
        }
        let mut snapshot = self.account.for_query(&Query::Playlists);
        snapshot.offline = rules.clone();
        let token = Arc::downgrade(&self.transfers.generation);
        let work_token = token.clone();
        self.transfers.fetching = true;
        self.jobs.run(
            Group::Browse,
            move || offline::plan(&c, &snapshot, || work_token.strong_count() > 0),
            move |app, result| {
                let transfers = &mut app.transfers;
                transfers.fetching = false;
                if token.strong_count() == 0 {
                    return;
                }
                match result {
                    Ok(plan) => {
                        // A warming server can transiently return an empty list.
                        let all_release =
                            !plan.is_empty() && plan.iter().all(|t| matches!(t, Task::Release(_)));
                        if all_release && app.account.offline.enabled() && !transfers.recheck {
                            transfers.recheck = true;
                            transfers.next_sync = Some(Instant::now() + Duration::from_secs(5));
                            return;
                        }
                        transfers.recheck = false;
                        transfers.force = false;
                        transfers.total = plan.len();
                        transfers.plan = plan;
                        transfers.failure = None;
                        transfers.next_sync = Some(
                            Instant::now()
                                + Duration::from_secs(if app.account.offline.library {
                                    900
                                } else {
                                    90
                                }),
                        );
                    }
                    Err(_) => {
                        transfers.failure = Some(
                            app.strings
                                .t("settings.offlineSettings.extendedOfflineSyncError")
                                .to_owned(),
                        );
                        transfers.next_sync = Some(Instant::now() + Duration::from_secs(60));
                    }
                }
            },
        );
    }

    fn run_task(&mut self, c: Catalog, task: Task) {
        let (id, manual, notice) = match &task {
            Task::Save(t, owner) => (t.id.clone(), *owner == Owner::User, t.title.clone()),
            Task::Release(id) | Task::Reassign(id, _) => (id.clone(), false, String::new()),
        };
        let settings = &self.prefs.downloads;
        let wifi_only = settings.wifi_only;
        let direct = self.account.streams.get(&id).cloned();
        let format = match &task {
            Task::Save(t, _) if !t.spoken() && direct.is_none() && c.client.is_some() => {
                settings.format.as_str()
            }
            _ => "raw",
        };
        let bitrate = if matches!(format, "raw" | "flac") {
            0
        } else {
            settings.bitrate
        };
        let quality = (format.to_owned(), bitrate);
        let mut label: String = notice
            .chars()
            .filter(|c| !c.is_control())
            .take(48)
            .collect();
        if format != "raw" {
            label.push_str(&format!(" · {}", format.to_ascii_uppercase()));
            if bitrate > 0 {
                let rate = self
                    .t("settings.streamingSettings.audioQualityKbps")
                    .replace("{{bitrate}}", &bitrate.to_string());
                label.push_str(&format!(" {rate}"));
            }
        }
        let token = Arc::downgrade(&self.transfers.generation);
        let weak = token.clone();
        self.transfers.active = true;
        self.downloading.insert(id.clone());
        self.jobs.run(
            Group::Transfers,
            move || {
                if weak.strong_count() == 0 {
                    return Err(DownloadError::from("Cancelled"));
                }
                match task {
                    Task::Save(t, owner) => {
                        transfer(&c, *t, direct, quality, wifi_only, owner, weak)
                    }
                    Task::Release(id) => c.files.release(&id, true).map_err(Into::into),
                    Task::Reassign(id, owner) => c.files.reassign(&id, owner).map_err(Into::into),
                }
            },
            move |app, result| {
                app.transfers.active = false;
                app.downloading.remove(&id);
                let cancelled = token.strong_count() == 0
                    || matches!(&result, Err(DownloadError::Other(e)) if e == "Cancelled");
                if manual && !cancelled && result.is_ok() {
                    app.account.offline.queued.pop_front();
                    app.transfers.queue_dirty = true;
                    app.tell(
                        app.t("tracks.offlineDownloadSuccessMessage")
                            .replace("{{title}}", &notice),
                    );
                }
                if manual && app.account.offline.queued.iter().any(|t| t.id == id) {
                    app.downloading.insert(id.clone());
                }
                if let Err(error) = result {
                    if !cancelled {
                        app.transfer_failed(manual.then_some(id), &label, error);
                    }
                    if !manual {
                        app.transfers.force = true;
                        app.transfers.next_sync = None;
                    }
                    return;
                }
                app.transfers.clear_retry();
                if manual || app.transfers.plan.len().is_multiple_of(20) {
                    app.refresh_downloads();
                }
            },
        );
    }

    fn transfer_failed(&mut self, manual_id: Option<String>, label: &str, error: DownloadError) {
        let retrying = self.transfers.retry_track == manual_id;
        self.transfers.retry_track = manual_id;
        let manual = self.transfers.retry_track.is_some();
        if manual
            && !retrying
            && matches!(
                error,
                DownloadError::Document {
                    code: None | Some(0),
                    ..
                }
            )
        {
            self.transfers.failure = None;
            self.transfers.retry_at = Some(Instant::now() + Duration::from_secs(2));
            return;
        }
        let message = download_failure(&self.strings, label, error);
        self.transfers.failure = Some(format!(
            "{message}\n{}",
            self.t("settings.offlineSettings.extendedOfflineSyncError")
        ));
        self.transfers.retry_at = Some(Instant::now() + Duration::from_secs(30));
        if manual {
            self.tell(message);
            self.account.offline.queued.rotate_left(1);
            self.transfers.queue_dirty = true;
        }
    }

    pub fn trim_prefetch(&mut self, clear: bool) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        self.transfers.cache_generation = Default::default();
        if !clear {
            self.transfers.cache_key = None;
        }
        let budget = if clear {
            0
        } else {
            self.prefs.downloads.budget()
        };
        let plays = self.account.play_count.clone();
        self.jobs.run(
            Group::Transfers,
            move || c.files.trim_cache(budget, &plays, &[]),
            move |app, result| match result {
                Err(e) => app.tell(e),
                Ok(stats) => {
                    app.transfers.cache_stats = stats;
                    if clear {
                        app.sync_player(true);
                    }
                }
            },
        );
    }

    fn prefetch(&mut self, c: &Catalog) {
        if !self.status.playing {
            return;
        }
        if !self.prefs.downloads.allow_cache() {
            self.transfers.cache_key = None;
            self.transfers.cache_generation = Default::default();
            return;
        }
        let queue = &self.account.queue;
        let Some(index) = queue.index() else { return };
        let count = self.prefs.downloads.cache_count.min(20);
        let upcoming = queue
            .tracks()
            .iter()
            .skip(index + 1)
            .take(count)
            .filter(|t| !t.spoken() && !t.imported() && !self.account.streams.contains_key(&t.id));
        let ids = upcoming.clone().map(|t| t.id.clone()).collect::<Vec<_>>();
        let (format, rate) = self.prefs.sound.stream(platform::network().cellular());
        let budget = self.prefs.downloads.budget();
        let key = (ids.clone(), format.clone(), rate, budget);
        if self.transfers.cache_key.as_ref() == Some(&key) {
            return;
        }
        self.transfers.cache_key = Some(key);
        self.transfers.cache_generation = Default::default();
        if ids.is_empty() {
            return;
        }
        let tracks: Vec<_> = upcoming.cloned().collect();
        let c = c.clone();
        let prefs = self.prefs.downloads.clone();
        let plays = self.account.play_count.clone();
        let token = Arc::downgrade(&self.transfers.cache_generation);
        let weak = token.clone();
        self.jobs.run(
            Group::Transfers,
            move || {
                let active = || weak.strong_count() > 0 && prefs.allow_cache();
                let mut stats = c.files.trim_cache(budget, &plays, &ids)?;
                let prefer_stream = prefs.prefer_stream
                    && platform::network().wifi()
                    && c.client
                        .as_ref()
                        .is_some_and(|s| s.kind() != backend::ServerType::Jellyfin);
                for track in tracks {
                    if !active() {
                        break;
                    }
                    let original = (format == "raw" || format == track.suffix)
                        && (rate == 0 || track.bitrate > 0 && track.bitrate <= rate);
                    if let Some(local) = c.files.playable_stream(
                        &track,
                        prefer_stream && original,
                        CachePolicy::Quality(&format, rate),
                    ) && local.url.starts_with("file:")
                    {
                        continue;
                    }
                    let stream = if let Some(client) = &c.client {
                        let chosen = if format == "raw" && rate > 0 {
                            "mp3"
                        } else {
                            &format
                        };
                        client.download_as(&track.id, chosen, rate)
                    } else if let Some(s) = c.files.stream(&track) {
                        s
                    } else {
                        continue;
                    };
                    if c.files
                        .cache_track(track, &stream, budget, (&format, rate), active)
                        .is_ok()
                    {
                        stats = c.files.trim_cache(budget, &plays, &ids)?;
                    }
                }
                Ok::<_, String>(stats)
            },
            move |app, result| {
                if token.strong_count() > 0
                    && let Ok(stats) = result
                {
                    app.transfers.cache_stats = stats;
                    if app.loaded {
                        app.sync_player(true);
                    }
                }
            },
        );
    }

    pub fn cache_playlist_listing(&mut self, q: &Query, data: &Listing) {
        if !self.account.offline.pending.is_empty() {
            return;
        }
        match q {
            Query::Playlists => {
                let mut previous: HashMap<_, _> = self
                    .account
                    .playlists
                    .drain(..)
                    .map(|p| (p.id, p.tracks))
                    .collect();
                self.account.playlists = data
                    .playlists
                    .iter()
                    .map(|p| LocalPlaylist {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        tracks: previous.remove(&p.id).unwrap_or_default(),
                    })
                    .collect();
            }
            Query::Playlist(id) => {
                if let Some(p) = self.account.playlists.iter_mut().find(|p| p.id == *id) {
                    p.tracks.clone_from(&data.music.tracks);
                } else {
                    return;
                }
            }
            _ => return,
        }
        self.persist();
    }

    pub fn stage_change(&mut self, change: Change) {
        self.account.offline.pending.push_back(change);
        self.persist();
    }
    pub(super) fn enqueue_star(&mut self, kind: ItemKind, id: String, initial: bool) {
        let state = !self.starred(kind, &id, initial);
        self.account.set_starred(kind, id.clone(), state, true);
        if kind == ItemKind::Track {
            self.account.queue.set_starred(&id, state);
        }
        self.favorites.insert((kind, id.clone()), state);
        self.stage_change(Change::Star(kind, id, state));
        self.invalidate(&Query::Favorites);
        self.invalidate(&Query::Albums(backend::AlbumOrder::Starred));
        self.invalidate(&Query::Downloads);
        self.tell(self.t("pendingChanges.autoSyncHint").to_string());
    }
    pub(super) fn enqueue_scrobble(&mut self, id: String, at: u64) {
        self.stage_change(Change::Scrobble(id, at));
    }

    fn replay_changes(&mut self, now: Instant) {
        if self.transfers.replaying || self.transfers.next_replay.is_some_and(|t| now < t) {
            return;
        }
        let Some(change) = self.account.offline.pending.front().cloned() else {
            return;
        };
        let Some(client) = self.client().cloned() else {
            return;
        };
        self.transfers.replaying = true;
        self.jobs.run(
            Group::Browse,
            move || change.submit(&client),
            |app, result| {
                app.transfers.replaying = false;
                if result.is_err() {
                    app.transfers.next_replay = Some(Instant::now() + Duration::from_secs(60));
                    app.tell(
                        app.t("pendingChanges.syncFailedMessage_one")
                            .replace("{{count}}", "1"),
                    );
                    return;
                }
                app.account.offline.pending.pop_front();
                if app.account.offline.pending.is_empty() {
                    app.clear_pages();
                    app.resync_downloads();
                }
                app.persist();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intermittent_document_gets_one_retry_at_the_front_then_stays_queued() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "ru");
        for id in ["first", "second"] {
            app.account.offline.queued.push_back(Track {
                id: id.into(),
                ..Default::default()
            });
        }
        let fail = |app: &mut Rustio| {
            app.transfer_failed(
                Some("first".into()),
                "Track · MP3 256",
                DownloadError::Document {
                    kind: "JSON",
                    code: Some(0),
                },
            );
        };
        let before = Instant::now();
        fail(&mut app);
        assert_eq!(app.account.offline.queued[0].id, "first");
        assert_eq!(app.transfers.retry_track.as_deref(), Some("first"));
        assert!(app.transfers.retry_at.unwrap() >= before + Duration::from_secs(2));
        assert!(app.notice.is_none());
        fail(&mut app);
        assert!(app.transfers.retry_at.unwrap() >= before + Duration::from_secs(30));
        assert_eq!(app.account.offline.queued[0].id, "second");
        assert_eq!(app.account.offline.queued[1].id, "first");
        assert!(app.transfers.queue_dirty);
        assert!(app.notice.as_ref().unwrap().0.contains("Subsonic 0"));
        assert!(
            app.transfers
                .failure
                .as_ref()
                .unwrap()
                .contains("Track · MP3 256")
        );
    }

    #[test]
    fn specific_server_error_is_readable_on_a_phone_without_an_immediate_retry() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "ru");
        app.account.offline.queued.push_back(Track {
            id: "gone".into(),
            ..Default::default()
        });
        let before = Instant::now();
        app.transfer_failed(
            Some("gone".into()),
            "Мой трек · MP3 256 кбит/c",
            DownloadError::Document {
                kind: "JSON",
                code: Some(70),
            },
        );
        assert!(app.transfers.retry_at.unwrap() >= before + Duration::from_secs(30));
        let message = app.notice.as_ref().unwrap().0.clone();
        assert!(message.contains("Мой трек"));
        assert!(message.contains("не найдены"));
        assert!(message.contains("HTTP 200 · JSON · Subsonic 70"));
        let output = app.ctx.clone().run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 640.),
                )),
                ..Default::default()
            },
            |ctx| app.draw(ctx),
        );
        let notice = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == message => Some(t),
                _ => None,
            })
            .unwrap();
        assert!(!notice.galley.elided);
        assert!(notice.galley.rows.len() >= 3);
        assert!(notice.galley.size().x <= 260.);
    }
}
