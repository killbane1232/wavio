use super::*;

pub(super) fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(12.);
    let r = row(ui, 38.);
    label(ui, r, text, 19., true, WHITE);
}

impl Rustio {
    pub(super) fn server_list(&mut self, ui: &mut Ui) {
        for (i, p) in self.prefs.profiles.clone().into_iter().enumerate() {
            let r = row(ui, 74.);
            let logo = match p.source {
                Source::Navidrome => "navidrome",
                Source::OpenSubsonic => "opensubsonic",
                Source::Jellyfin => "jellyfin",
                Source::Local => "library",
                Source::WebDav => "server",
            };
            icon(ui, r.left_center() + vec2(18., 0.), logo, 32., WHITE);
            label(ui, part(r, 49., 42.), &p.label(), 16., true, WHITE);
            if hit(ui, part(r, 0., 44.)).clicked() {
                if self.catalog.is_some() {
                    self.logout();
                }
                self.login = crate::app::Login {
                    profile: p,
                    ..Default::default()
                };
                self.nav.sheet = None;
                return;
            }
            if icon_button(
                ui,
                rect(r.right_center() - vec2(20., 0.), 40.),
                "x",
                18.,
                MUTED,
            ) {
                self.prefs.profiles.remove(i);
                self.save_prefs();
                break;
            }
        }
        if action(ui, "plus", self.t("servers.addServer")) {
            if self.catalog.is_some() {
                self.logout();
            }
            self.login = Default::default();
            self.nav.sheet = None;
        }
    }

    pub(super) fn sheet(&mut self, ui: &mut Ui, sheet: Sheet) {
        match sheet {
            Sheet::UpdateAvailable => self.update_dialog(ui),
            Sheet::Appearance(panel) => self.appearance_panel(ui, panel),
            Sheet::Playback(panel) => self.playback_panel(ui, panel),
            Sheet::TrackInfo(t) => self.track_info(ui, &t),
            Sheet::TrackSort(fields) => self.track_sort_sheet(ui, &fields),
            Sheet::Profile => {
                heading(ui, &self.login.profile.label());
                for (icon_name, key, target) in [
                    ("list-music", "shared.sidebar.queue", Page::Queue),
                    ("bookmark", "player.bookmarks", Page::Bookmarks),
                    ("settings", "shared.sidebar.settings", Page::Settings),
                    ("server", "shared.sidebar.servers", Page::Servers),
                ] {
                    if action(ui, icon_name, self.t(key)) {
                        self.nav.push(target);
                    }
                }
                if action(ui, "download", self.t("library.downloadedTracks")) {
                    self.nav.list(
                        Query::Downloads,
                        self.t("library.downloadedTracks").to_owned(),
                        None,
                    );
                }
                if action(ui, "log-out", self.t("shared.sidebar.logout")) {
                    self.logout();
                }
            }
            Sheet::Servers => self.server_list(ui),
            Sheet::Create => {
                heading(ui, self.t("create.title"));
                for (icon_name, key, target) in [
                    (
                        "list-plus",
                        "create.playlistTitle",
                        Sheet::NewPlaylist(vec![]),
                    ),
                    (
                        "radio",
                        "create.internetRadioStationTitle",
                        Sheet::NewStation,
                    ),
                    ("podcast", "create.podcastChannelTitle", Sheet::NewPodcast),
                ] {
                    if (matches!(target, Sheet::NewPodcast) && !self.prefs.appearance.podcasts)
                        || (matches!(target, Sheet::NewStation) && !self.prefs.appearance.radio)
                    {
                        continue;
                    }
                    if action(ui, icon_name, self.t(key)) {
                        self.nav.open(target);
                    }
                }
            }
            Sheet::NewStation
            | Sheet::NewPodcast
            | Sheet::Taddy
            | Sheet::RemovePodcast(_)
            | Sheet::RemoveStation(_) => self.media_form(ui, sheet),
            Sheet::NewPlaylist(_) | Sheet::AddToPlaylist(_) | Sheet::DeletePlaylist(_) => {
                self.playlist_form(ui, sheet)
            }
            Sheet::Track(track, index) => self.track_menu(ui, track, index),
            Sheet::Rating(_) | Sheet::RemoveFromPlaylist(..) => self.track_action_form(ui, sheet),
            Sheet::PlaylistTrack(track, id, index) => {
                self.track_menu(ui, track.clone(), None);
                if action(ui, "trash", self.t("tracks.removeFromPlaylist")) {
                    self.nav.open(Sheet::RemoveFromPlaylist(track, id, index));
                }
            }
            Sheet::ClearQueue => {
                let history = self.nav.history;
                heading(
                    ui,
                    self.t(if history {
                        "queue.clearHistoryConfirmTitle"
                    } else {
                        "queue.clearConfirmTitle"
                    }),
                );
                ui.add(
                    Label::new(
                        RichText::new(self.t(if history {
                            "queue.clearHistoryConfirmMessage"
                        } else {
                            "queue.clearConfirmMessage"
                        }))
                        .font(font(16., false))
                        .color(SOFT),
                    )
                    .wrap(),
                );
                ui.add_space(18.);
                if button(ui, self.t("shared.clear")) {
                    if history {
                        self.account.history.clear();
                        self.invalidate(&Query::History);
                        self.persist();
                    } else {
                        self.account.queue.clear_upcoming();
                        self.sync_player(true);
                    }
                    self.nav.sheet = None;
                }
                if action(ui, "x", self.t("shared.cancel")) {
                    self.nav.sheet = None;
                }
            }
            Sheet::Timer => {
                heading(ui, self.t("player.sleepTimer"));
                if let Some(deadline) = self.timer {
                    let seconds = deadline.saturating_duration_since(Instant::now()).as_secs();
                    let r = row(ui, 42.);
                    center(ui, r, &clock(seconds), 22., true, GREEN);
                }
                for minutes in [0u64, 5, 10, 15, 20, 30, 45, 60, 90] {
                    let text = if minutes == 0 {
                        self.t("player.sleepTimerOff").into()
                    } else {
                        self.t("player.sleepTimerMinutes_other")
                            .replace("{{count}}", &minutes.to_string())
                    };
                    if action(ui, if minutes == 0 { "x" } else { "timer" }, &text) {
                        let seconds = (minutes != 0).then_some(minutes * 60);
                        self.timer = seconds.map(|s| Instant::now() + Duration::from_secs(s));
                        self.audio.sleep(seconds);
                        self.nav.sheet = None;
                    }
                }
            }
            Sheet::Speed => {
                heading(ui, self.t("player.playbackSpeed"));
                for speed in [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2., 2.5, 3.] {
                    if action(
                        ui,
                        if self.speed == speed {
                            "check"
                        } else {
                            "audio-lines"
                        },
                        &format!("{speed}×"),
                    ) {
                        self.speed = speed;
                        self.audio.set_speed(speed);
                        self.nav.sheet = None;
                    }
                }
            }
        }
    }

    fn track_info(&self, ui: &mut Ui, t: &Track) {
        heading(ui, self.t("tracks.trackInfoModalTitle"));
        let number = |n: u32| if n > 0 { n.to_string() } else { String::new() };
        for (key, value) in [
            ("title", t.title.clone()),
            ("artist", t.artist.clone()),
            ("album", t.album.clone()),
            ("track", number(t.track)),
            ("year", number(t.year)),
            ("genres", t.genre.clone()),
            (
                "duration",
                if t.duration > 0 {
                    clock(t.duration)
                } else {
                    String::new()
                },
            ),
            ("codec", t.suffix.to_uppercase()),
            (
                "bitRate",
                if t.bitrate > 0 {
                    format!("{} kbps", t.bitrate)
                } else {
                    String::new()
                },
            ),
        ] {
            if !value.is_empty() {
                ui.add(
                    Label::new(
                        RichText::new(self.t(&format!("tracks.infoModal.{key}")))
                            .font(font(14., false))
                            .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add(Label::new(RichText::new(value).font(font(17., false)).color(WHITE)).wrap());
                ui.add_space(12.);
            }
        }
    }

    pub(super) fn enqueue_track(&mut self, t: Track, next: bool) {
        let added = if next {
            self.account.queue.insert_next(vec![t])
        } else {
            self.account.queue.append(vec![t])
        };
        if added == 0 {
            return;
        }
        if self.account.queue.current().is_none() {
            self.account.queue.select(0);
        }
        self.sync_player(true);
        self.tell(
            self.t(if next {
                "shared.addedToPlayNextMessage_one"
            } else {
                "shared.addedToQueueMessage_one"
            })
            .replace("{{count}}", "1"),
        );
    }

    fn track_menu(&mut self, ui: &mut Ui, t: Track, index: Option<usize>) {
        let r = row(ui, 80.);
        self.art(
            ui,
            rect(r.left_center() + vec2(30., 0.), 60.),
            t.cover.as_deref(),
            "music",
        );
        label(
            ui,
            part(r, 74., 0.).translate(vec2(0., -12.)),
            &t.title,
            17.,
            true,
            WHITE,
        );
        label(
            ui,
            part(r, 74., 0.).translate(vec2(0., 12.)),
            &t.artist,
            15.,
            false,
            MUTED,
        );
        let external = self.account.streams.contains_key(&t.id);
        if self.account.queue.current().is_some_and(|x| x.id == t.id) {
            if !t.id.starts_with("radio:") {
                let at = clock(self.status.position.max(0.) as u64);
                let title = self.t("player.setBookmarkAt").replace("{{time}}", &at);
                if action(ui, "bookmark", &title) {
                    self.nav.sheet = None;
                    self.bookmark_current();
                }
                if action(ui, "bookmark", self.t("player.bookmarks")) {
                    self.nav.push(Page::Bookmarks);
                }
            }
            if action(ui, "timer", self.t("player.sleepTimer")) {
                self.nav.open(Sheet::Timer);
            }
            if action(ui, "audio-lines", self.t("player.playbackSpeed")) {
                self.nav.open(Sheet::Speed);
            }
        }
        if !external && !t.spoken() {
            let liked = self.starred(ItemKind::Track, &t.id, t.starred);
            if action(
                ui,
                if liked { "heart-filled" } else { "heart" },
                self.t(if liked {
                    "pendingChanges.actions.unstar"
                } else {
                    "tracks.addToFavorites"
                }),
            ) {
                self.star(ItemKind::Track, t.id.clone(), t.starred);
                self.nav.sheet = None;
            }
            if action(ui, "list-plus", self.t("tracks.addToPlaylist")) {
                self.nav.open(Sheet::AddToPlaylist(t.clone()));
            }
            if action(ui, "star", self.t("tracks.rate")) {
                self.nav.open(Sheet::Rating(t.clone()));
            }
            if self.client().is_some() && action(ui, "disc-3", self.t("tracks.similarSongs")) {
                self.nav.list(
                    Query::Similar(t.id.clone()),
                    self.t("tracks.similarSongsTitle")
                        .replace("{{title}}", &t.title),
                    None,
                );
            }
        }
        for (icon_name, key, next) in [
            ("list-start", "tracks.playNext", true),
            ("list-end", "tracks.addToQueue", false),
        ] {
            if action(ui, icon_name, self.t(key)) {
                self.enqueue_track(t.clone(), next);
                self.nav.sheet = None;
            }
        }
        if let Some(i) = index
            && self
                .account
                .queue
                .tracks()
                .get(i)
                .is_some_and(|x| x.id == t.id)
            && action(ui, "trash", self.t("queue.removeFromQueue"))
        {
            let current = self.account.queue.index() == Some(i);
            if current {
                self.save_podcast_progress(false);
            }
            self.account.queue.remove(i);
            self.sync_player(!current);
            self.nav.sheet = None;
        }
        if action(ui, "info", self.t("tracks.getInfo")) {
            self.nav.open(Sheet::TrackInfo(t.clone()));
        }
        if !t.spoken() && !t.album_id.is_empty() && action(ui, "disc-3", self.t("tracks.goToAlbum"))
        {
            self.nav.list(
                Query::Album(t.album_id.clone()),
                t.album.clone(),
                t.cover.clone(),
            );
        }
        if !t.spoken()
            && !t.artist_id.is_empty()
            && action(ui, "users", self.t("tracks.goToArtist"))
        {
            self.nav
                .list(Query::Artist(t.artist_id.clone()), t.artist.clone(), None);
        }
        if (external || self.login.profile.source != Source::Local) && !t.id.starts_with("radio:") {
            let saved = self.downloaded(&t);
            let busy = self.downloading.contains(&t.id);
            let key = if busy {
                "tracks.downloadingForOffline"
            } else if saved {
                "tracks.removeOfflineDownload"
            } else {
                "tracks.downloadForOffline"
            };
            if action(ui, if saved { "trash" } else { "download" }, self.t(key)) && !busy {
                self.download(t, saved);
                self.nav.sheet = None;
            }
        }
    }
}
