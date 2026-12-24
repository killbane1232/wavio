use super::*;
use crate::backend::{self as service, Podcast, ServerType, Station};

#[derive(Clone, Copy)]
enum Media<'a> {
    Station(&'a Station, bool),
    Podcast(&'a Podcast, bool),
}

fn external_cover(cover: Option<&str>) -> Option<String> {
    cover.map(|url| format!("taddy-cover:{url}"))
}

fn heading(ui: &mut Ui, title: &str) {
    let area = row(ui, 52.);
    label(ui, area, title, 20., true, WHITE);
}

fn help(ui: &mut Ui, message: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(message)
                .font(font(15., false))
                .color(MUTED),
        )
        .wrap(),
    );
    ui.add_space(16.);
}

fn address(text: &str) -> Option<String> {
    let url = url::Url::parse(text.trim()).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

impl Rustio {
    pub(super) fn episode_rows(&mut self, ui: &mut Ui, episodes: &[Track], source: &str) {
        let height = 88.;
        let all = row(ui, height * episodes.len() as f32);
        let first = ((ui.clip_rect().top() - all.top()) / height).floor() as usize;
        let end = ((ui.clip_rect().bottom() - all.top()) / height).ceil() as usize;
        for (i, episode) in episodes.iter().enumerate().take(end).skip(first) {
            ui.push_id(("episode", i), |ui| {
                let area = Rect::from_min_size(
                    all.min + vec2(0., height * i as f32),
                    vec2(all.width(), height),
                );
                let id = ui.id().with(("spoken-swipe", &episode.id));
                let (dx, fired) =
                    super::queue::swipe(ui, area, id, false, self.swipe_action(episode));
                if fired {
                    self.handle_swipe(episode.clone());
                    return;
                }
                let area = area.translate(vec2(dx, 0.));
                let artwork = rect(area.left_center() + vec2(30., 0.), 60.);
                self.art(
                    ui,
                    artwork,
                    episode.cover.as_deref(),
                    if episode.audiobook {
                        "headphones"
                    } else {
                        "podcast"
                    },
                );
                let active = self
                    .account
                    .queue
                    .current()
                    .is_some_and(|t| t.id == episode.id);
                let info = part(area, 72., 40.);
                let mut title = egui::text::LayoutJob::simple(
                    episode.title.clone(),
                    font(16., true),
                    if active { GREEN } else { WHITE },
                    info.width().max(1.),
                );
                title.wrap.max_rows = 2;
                let text = ui.painter().layout_job(title);
                ui.painter()
                    .galley(info.left_top() + vec2(0., 10.), text, WHITE);
                let detail = info.translate(vec2(0., 22.));
                let mut left = 0.;
                if self.episode_finished(episode) {
                    icon(
                        ui,
                        detail.left_center() + vec2(9., 0.),
                        "circle-check",
                        17.,
                        GREEN,
                    );
                    left += 23.;
                }
                if self.downloaded(episode) {
                    icon(
                        ui,
                        detail.left_center() + vec2(left + 9., 0.),
                        "download",
                        16.,
                        GREEN,
                    );
                    left += 23.;
                }
                let caption = if let Some(position) = self.resume_position(episode) {
                    if episode.duration > 0 {
                        let fraction = (position / episode.duration as f64).clamp(0., 1.) as f32;
                        let line = Rect::from_min_size(
                            artwork.left_bottom() - vec2(0., 4.),
                            vec2(artwork.width(), 4.),
                        );
                        ui.painter().rect_filled(line, 2, INK);
                        ui.painter().rect_filled(
                            line.with_max_x(line.left() + fraction * line.width()),
                            2,
                            GREEN,
                        );
                        let remaining = episode.duration.saturating_sub(position as u64);
                        if episode.audiobook {
                            self.t("audiobooks.timeLeft")
                                .replace("{{time}}", &clock(remaining))
                        } else {
                            self.t("podcasts.timeLeft")
                                .replace("{{minutes}}", &remaining.div_ceil(60).to_string())
                        }
                    } else {
                        clock(position as u64)
                    }
                } else if episode.duration > 0 {
                    clock(episode.duration)
                } else {
                    episode.artist.clone()
                };
                label(ui, part(detail, left, 0.), &caption, 14., false, MUTED);
                if icon_button(
                    ui,
                    rect(area.right_center() - vec2(14., 0.), 40.),
                    "ellipsis-vertical",
                    23.,
                    SOFT,
                ) {
                    self.nav.open(Sheet::Track(episode.clone(), None));
                }
                if hit(ui, part(area, 0., 38.)).clicked() {
                    self.play_selection(episodes, i, Some(source.into()), Some(false));
                }
            });
        }
    }

    pub(super) fn media(&mut self, ui: &mut Ui, podcasts: bool) {
        let discovery = if podcasts {
            !self.account.taddy_key.is_empty() && !self.account.taddy_user.is_empty()
        } else {
            self.prefs.radio
        };
        let bar = row(ui, 40.);
        if discovery {
            let placeholder = self
                .t(if podcasts {
                    "podcasts.searchPlaceholder"
                } else {
                    "internetRadioStations.searchPlaceholder"
                })
                .to_owned();
            let area = part(bar, 0., 52.);
            ui.painter().rect_filled(area, 8, CARD);
            let search = icon_button(
                ui,
                rect(area.left_center() + vec2(21., 0.), 40.),
                "search",
                20.,
                MUTED,
            );
            let edit = input(
                ui,
                part(area, 43., 34.),
                &mut self.nav.media_search,
                &placeholder,
                false,
                false,
            );
            if search || edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.nav.media_query = self.nav.media_search.trim().into();
            }
            if self.nav.media_search.is_empty() {
                self.nav.media_query.clear();
            } else if icon_button(
                ui,
                rect(area.right_center() - vec2(17., 0.), 34.),
                "x",
                18.,
                MUTED,
            ) {
                self.nav.media_search.clear();
                self.nav.media_query.clear();
            }
        }
        if icon_button(
            ui,
            rect(bar.right_center() - vec2(18., 0.), 40.),
            "plus",
            25.,
            WHITE,
        ) {
            self.nav.open(if podcasts {
                Sheet::NewPodcast
            } else {
                Sheet::NewStation
            });
        }
        ui.add_space(16.);
        let query = self.nav.media_query.clone();
        if discovery && !query.is_empty() {
            let key = if podcasts {
                Query::Taddy(query)
            } else {
                Query::Radio(query)
            };
            self.media_section(ui, key, "shared.search");
            return;
        }
        if podcasts {
            let continuing: Vec<_> = self
                .account
                .history
                .iter()
                .filter(|t| t.podcast && self.resume_position(t).is_some())
                .take(3)
                .cloned()
                .collect();
            if !continuing.is_empty() {
                let title = self.t("podcasts.resumeListening").to_owned();
                heading(ui, &title);
                self.episode_rows(ui, &continuing, &title);
            }
            if discovery && !self.account.subscriptions.is_empty() {
                let shows = self.account.subscriptions.clone();
                self.media_grid(ui, shows.iter().map(|s| Media::Podcast(s, true)));
            }
            self.media_section(ui, Query::Podcasts, "podcasts.yourPodcasts");
            if discovery {
                self.media_section(
                    ui,
                    Query::Taddy(String::new()),
                    "internetRadioStations.popular",
                );
            } else {
                ui.add_space(16.);
                help(ui, self.t("podcasts.taddyDiscoveryHint"));
            }
            if action(ui, "settings", self.t("settings.menu.podcasts.description")) {
                self.nav.open(Sheet::Taddy);
                self.nav.fields[0].clone_from(&self.account.taddy_user);
            }
        } else {
            if !self.account.stations.is_empty() {
                let stations = self.account.stations.clone();
                self.media_grid(ui, stations.iter().map(|s| Media::Station(s, false)));
            }
            if self.server_radio() {
                self.media_section(ui, Query::Stations, "internetRadioStations.yourStations");
            }
            if discovery {
                self.media_section(ui, Query::TopRadio, "internetRadioStations.topVoted");
                self.media_section(
                    ui,
                    Query::Radio(String::new()),
                    "internetRadioStations.popular",
                );
            }
            if !discovery && !self.server_radio() && self.account.stations.is_empty() {
                help(ui, self.t("create.internetRadioStationDescription"));
            }
        }
    }

    fn server_radio(&self) -> bool {
        self.client()
            .is_some_and(|c| c.kind() != ServerType::Jellyfin)
    }

    fn media_section(&mut self, ui: &mut Ui, key: Query, title: &str) {
        let Some(data) = self.listing(key.clone()) else {
            heading(ui, self.t(title));
            self.loading(ui, &key);
            return;
        };
        let shows = matches!(key, Query::Podcasts | Query::Taddy(_));
        let directory = key != Query::Stations && key != Query::Podcasts;
        let mut entries: Vec<Media<'_>> = if shows {
            data.podcasts
                .iter()
                .map(|show| Media::Podcast(show, directory))
                .collect()
        } else {
            data.stations
                .iter()
                .filter(|s| directory || !self.account.stations.contains(s))
                .map(|s| Media::Station(s, !directory))
                .collect()
        };
        if key == Query::Stations && entries.is_empty() {
            return;
        }
        heading(ui, self.t(title));
        if entries.is_empty() {
            help(
                ui,
                self.t(if key == Query::Podcasts {
                    "podcasts.noServerPodcasts"
                } else {
                    "shared.noData"
                }),
            );
            return;
        }
        if !self.nav.media_query.is_empty() {
            for entry in entries {
                let r = row(ui, 80.);
                self.media_tile(ui, r, entry, false, false);
            }
            return;
        }
        egui::ScrollArea::horizontal()
            .id_salt(("media", &key))
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(24., 0.);
                    for entry in entries.drain(..) {
                        let r = ui
                            .allocate_exact_size(vec2(128., 184.), egui::Sense::hover())
                            .0;
                        self.media_tile(ui, r, entry, true, false);
                    }
                });
            });
        ui.add_space(8.);
    }

    fn media_grid<'a>(&mut self, ui: &mut Ui, entries: impl Iterator<Item = Media<'a>>) {
        let side = ((ui.available_width() - 48.) / 4.).max(40.);
        let mut area = Rect::NOTHING;
        for (index, entry) in entries.enumerate() {
            let column = index % 4;
            if column == 0 {
                area = row(ui, side + 16.);
            }
            let r = Rect::from_min_size(
                area.min + vec2(column as f32 * (side + 16.), 0.),
                vec2(side, side),
            );
            self.media_tile(ui, r, entry, false, true);
        }
    }

    fn media_tile(&mut self, ui: &mut Ui, r: Rect, entry: Media<'_>, carousel: bool, grid: bool) {
        if !ui.is_rect_visible(r) {
            return;
        }
        let side = if carousel || grid { r.width() } else { 64. };
        let art = Rect::from_min_size(r.min, vec2(side, side));
        let (title, subtitle, fallback, cover, remove, liked) = match entry {
            Media::Podcast(show, taddy) => {
                let external = taddy || self.account.feeds.iter().any(|f| f.id == show.id);
                let cover = if external {
                    external_cover(show.cover.as_deref())
                } else {
                    show.cover.clone()
                };
                (
                    &show.title,
                    &show.author,
                    "podcast",
                    cover,
                    !taddy,
                    self.account.subscriptions.iter().any(|s| s.id == show.id),
                )
            }
            Media::Station(station, server) => {
                let local = station.id.starts_with("local:");
                (
                    &station.name,
                    &station.homepage,
                    "radio",
                    external_cover(station.image.as_deref()),
                    server || local,
                    self.account.stations.iter().any(|s| s.url == station.url),
                )
            }
        };
        let open = hit(ui, r).on_hover_text(title).clicked();
        self.art(ui, art, cover.as_deref(), fallback);
        if !grid {
            let base = if carousel {
                r.min + vec2(0., 135.)
            } else {
                r.min + vec2(80., 10.)
            };
            let width = if carousel {
                r.width()
            } else {
                (r.width() - 124.).max(1.)
            };
            let name = Rect::from_min_size(base, vec2(width, 20.));
            label(
                ui,
                name,
                title,
                if carousel { 14. } else { 16. },
                true,
                WHITE,
            );
            label(
                ui,
                name.translate(vec2(0., 21.)),
                subtitle,
                14.,
                false,
                MUTED,
            );
        }
        let overlay = grid || carousel;
        let point = if overlay {
            art.right_bottom() - vec2(17., 17.)
        } else {
            r.right_center() - vec2(20., 6.)
        };
        if overlay {
            ui.painter()
                .circle_filled(point, 15., Color32::from_black_alpha(170));
        }
        let icon = if remove {
            "trash"
        } else if liked {
            "heart-filled"
        } else {
            "heart"
        };
        let changed = icon_button(
            ui,
            rect(point, 34.),
            icon,
            17.,
            if !remove && liked { GREEN } else { WHITE },
        );
        if changed {
            match entry {
                Media::Podcast(p, false) => self.nav.open(Sheet::RemovePodcast(p.clone())),
                Media::Podcast(p, true) => {
                    self.account.subscriptions.retain(|s| s.id != p.id);
                    if !liked {
                        self.account.subscriptions.insert(0, p.clone());
                    }
                    self.persist();
                    self.tell(
                        self.t(if liked {
                            "podcasts.removeFromFavoritesSuccessMessage"
                        } else {
                            "podcasts.addToFavoritesSuccessMessage"
                        })
                        .to_owned(),
                    );
                }
                Media::Station(s, _) if remove => self.nav.open(Sheet::RemoveStation(s.clone())),
                Media::Station(s, _) => {
                    self.account.stations.retain(|other| other.url != s.url);
                    if !liked {
                        self.account.stations.insert(0, s.clone());
                    }
                    self.persist();
                    self.invalidate(&Query::Stations);
                    self.tell(
                        self.t(if liked {
                            "internetRadioStations.removeFromFavoritesSuccessMessage"
                        } else {
                            "internetRadioStations.addToFavoritesSuccessMessage"
                        })
                        .to_owned(),
                    );
                }
            }
        } else if open {
            match entry {
                Media::Station(station, _) => self.play_station(station),
                Media::Podcast(show, taddy) => self.nav.list(
                    Query::Episodes(show.id.clone(), taddy),
                    show.title.clone(),
                    cover,
                ),
            }
        }
    }

    pub(super) fn media_form(&mut self, ui: &mut Ui, sheet: Sheet) {
        match sheet {
            Sheet::NewStation => {
                heading(ui, self.t("internetRadioStations.newTitle"));
                self.media_field(ui, 0, "internetRadioStations.namePlaceholder", false);
                self.media_field(ui, 1, "internetRadioStations.streamUrlPlaceholder", false);
                if button(ui, self.t("shared.create")) {
                    let name = self.nav.fields[0].trim().to_owned();
                    let Some(url) = address(&self.nav.fields[1]).filter(|_| !name.is_empty())
                    else {
                        self.tell(self.t("internetRadioStations.newErrorMessage").to_owned());
                        return;
                    };
                    self.close_media_form();
                    if self.server_radio()
                        && let Some(server) = self.client().cloned()
                    {
                        self.jobs.run(
                            Group::Browse,
                            move || server.add_station(&name, &url),
                            |app, result| {
                                app.media_saved(
                                    result,
                                    Query::Stations,
                                    "internetRadioStations.newSuccessMessage",
                                );
                            },
                        );
                    } else {
                        let id = format!("local:{:x}", md5::compute(url.as_bytes()));
                        self.account.stations.retain(|s| s.url != url);
                        self.account.stations.insert(
                            0,
                            Station {
                                id,
                                name,
                                url,
                                ..Default::default()
                            },
                        );
                        self.persist();
                        self.media_saved(
                            Ok(()),
                            Query::Stations,
                            "internetRadioStations.newSuccessMessage",
                        );
                    }
                }
            }
            Sheet::NewPodcast => {
                heading(ui, self.t("podcasts.newChannelTitle"));
                self.media_field(ui, 0, "podcasts.channelUrlPlaceholder", false);
                if button(ui, self.t("podcasts.subscribe")) {
                    let Some(url) = address(&self.nav.fields[0]) else {
                        self.tell(self.t("podcasts.invalidFeedErrorMessage").to_owned());
                        return;
                    };
                    self.close_media_form();
                    if let Some(server) = self
                        .client()
                        .cloned()
                        .filter(|c| c.kind() == ServerType::OpenSubsonic)
                    {
                        self.jobs.run(
                            Group::Browse,
                            move || server.add_podcast(&url),
                            |app, result| {
                                app.media_saved(
                                    result,
                                    Query::Podcasts,
                                    "podcasts.newChannelSuccessMessage",
                                );
                            },
                        );
                    } else {
                        self.jobs.run(
                            Group::Browse,
                            move || service::read_feed(&url).map(|(show, _)| show),
                            |app, result| match result {
                                Ok(show) => {
                                    app.account.feeds.retain(|s| s.id != show.id);
                                    app.account.feeds.insert(0, show);
                                    app.persist();
                                    app.media_saved(
                                        Ok(()),
                                        Query::Podcasts,
                                        "podcasts.newChannelSuccessMessage",
                                    );
                                }
                                Err(_) => {
                                    app.tell(app.t("podcasts.newChannelErrorMessage").to_owned())
                                }
                            },
                        );
                    }
                }
            }
            Sheet::RemovePodcast(p) => {
                heading(ui, &p.title);
                help(ui, self.t("podcasts.deleteChannelConfirmTitle"));
                if button(ui, self.t("shared.delete")) {
                    self.close_media_form();
                    self.invalidate(&Query::Episodes(p.id.clone(), false));
                    if self.account.feeds.iter().any(|s| s.id == p.id) {
                        self.account.feeds.retain(|s| s.id != p.id);
                        self.persist();
                        self.media_saved(
                            Ok(()),
                            Query::Podcasts,
                            "podcasts.deleteChannelSuccessMessage",
                        );
                    } else if let Some(server) = self.client().cloned() {
                        self.jobs.run(
                            Group::Browse,
                            move || server.delete_podcast(&p.id),
                            |app, result| {
                                app.media_saved(
                                    result,
                                    Query::Podcasts,
                                    "podcasts.deleteChannelSuccessMessage",
                                );
                            },
                        );
                    }
                }
            }
            Sheet::RemoveStation(s) => {
                heading(ui, &s.name);
                help(
                    ui,
                    self.t("internetRadioStations.deleteInternetRadioStationConfirmTitle"),
                );
                if button(ui, self.t("shared.delete")) {
                    self.close_media_form();
                    let success = "internetRadioStations.deleteInternetRadioStationSuccessMessage";
                    if self.account.stations.contains(&s) {
                        self.account.stations.retain(|item| item != &s);
                        self.persist();
                        self.media_saved(Ok(()), Query::Stations, success);
                    } else if let Some(server) = self.client().cloned() {
                        self.jobs.run(
                            Group::Browse,
                            move || server.delete_station(&s.id),
                            move |app, result| {
                                app.media_saved(result, Query::Stations, success);
                            },
                        );
                    }
                }
            }
            Sheet::Taddy => {
                heading(ui, self.t("settings.podcastSettings.title"));
                help(
                    ui,
                    self.t("settings.podcastSettings.configurePodcastsDescription"),
                );
                self.media_field(ui, 0, "settings.podcastSettings.userIdPlaceholder", false);
                self.media_field(ui, 1, "settings.podcastSettings.apiKeyPlaceholder", true);
                if button(ui, self.t("settings.podcastSettings.testAndSaveAction")) {
                    let user = self.nav.fields[0].trim().to_owned();
                    let key = self.nav.fields[1].trim().to_owned();
                    if user.is_empty() || key.is_empty() {
                        self.tell(
                            self.t("settings.podcastSettings.configurePodcastsErrorMessage")
                                .to_owned(),
                        );
                        return;
                    }
                    self.close_media_form();
                    self.jobs.run(
                        Group::Browse,
                        move || service::validate_taddy(&user, &key).map(|()| (user, key)),
                        |app, result| match result {
                            Ok((user, key)) => {
                                app.account.taddy_user = user;
                                app.account.taddy_key = key;
                                app.clear_pages();
                                app.persist();
                                app.tell(
                                    app.t(
                                        "settings.podcastSettings.configurePodcastsSuccessMessage",
                                    )
                                    .to_owned(),
                                );
                            }
                            Err(_) => app.tell(
                                app.t("settings.podcastSettings.configurePodcastsErrorMessage")
                                    .to_owned(),
                            ),
                        },
                    );
                }
                if !self.account.taddy_key.is_empty()
                    && action(
                        ui,
                        "trash",
                        self.t("settings.podcastSettings.removePodcastConfigConfirmLabel"),
                    )
                {
                    self.account.taddy_key.clear();
                    self.account.taddy_user.clear();
                    self.close_media_form();
                    self.clear_pages();
                    self.persist();
                    self.tell(
                        self.t("settings.podcastSettings.removePodcastConfigSuccessMessage")
                            .to_owned(),
                    );
                }
            }
            _ => {}
        }
    }

    fn media_field(&mut self, ui: &mut Ui, index: usize, key: &str, secret: bool) {
        let hint = self.t(key).to_owned();
        field(ui, &mut self.nav.fields[index], &hint, secret);
        ui.add_space(16.);
    }

    fn close_media_form(&mut self) {
        self.nav.sheet = None;
        self.nav.fields = Default::default();
    }

    fn media_saved(&mut self, result: Result<(), String>, key: Query, success: &str) {
        match result {
            Ok(()) => {
                self.invalidate(&key);
                self.tell(self.t(success).to_owned());
            }
            Err(reason) => self.tell(reason),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn radio_and_podcast_views_render_at_phone_width_without_requests() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Rustio::new(ctx.clone(), folder.path().to_owned(), "ru");
        let station = Station {
            id: "station".into(),
            name: "Station".into(),
            url: "https://radio.example/live".into(),
            ..Default::default()
        };
        let show = Podcast {
            id: "podcast".into(),
            title: "Series".into(),
            author: "Editor".into(),
            ..Default::default()
        };
        app.account.subscriptions.push(show.clone());
        app.account.stations.push(station.clone());
        app.account.taddy_key = "test".into();
        app.account.taddy_user = "test".into();
        let data = Arc::new(Listing {
            stations: vec![station.clone(); 20],
            podcasts: vec![show.clone(); 20],
            ..Default::default()
        });
        for key in [
            Query::Podcasts,
            Query::Taddy(String::new()),
            Query::TopRadio,
            Query::Radio(String::new()),
        ] {
            app.pages.put(key, data.clone());
        }
        let forms = [
            Sheet::NewPodcast,
            Sheet::NewStation,
            Sheet::Taddy,
            Sheet::RemovePodcast(show),
            Sheet::RemoveStation(station),
        ];
        for index in 0..forms.len() + 2 {
            let frame = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 680.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let width = ui.available_width();
                        ScrollArea::vertical().show(ui, |ui| {
                            ui.set_width(width);
                            if index < 2 {
                                app.media(ui, index == 0);
                            } else {
                                app.media_form(ui, forms[index - 2].clone());
                            }
                            assert!(ui.min_rect().width() <= width + 1.);
                        });
                    });
                },
            );
            assert!(!frame.shapes.is_empty());
            assert!(app.pending.is_empty());
        }
    }

    #[test]
    fn url_forms_accept_http_only_without_inline_credentials() {
        assert_eq!(
            address("  https://host/rss  ").as_deref(),
            Some("https://host/rss")
        );
        for invalid in [
            "file:///tmp/library",
            "javascript:1",
            "https://user:pass@host/",
        ] {
            assert!(address(invalid).is_none());
        }
    }
}
