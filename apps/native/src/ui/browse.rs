use super::*;
use crate::appearance::{Appearance, PlaylistRow, Shortcut};
use crate::backend::Album;

#[derive(Clone, Copy)]
pub(super) enum Section {
    Shortcuts,
    Albums(AlbumOrder),
    Playlists,
    RandomSongs,
    Artists,
    StarredSongs,
    Podcasts,
    Radio,
    MoreFromArtist,
    SongsByGenre,
}

pub(super) const SECTIONS: [(&str, Section); 14] = [
    (
        "settings.displaySettings.homeSections.recentPlays",
        Section::Shortcuts,
    ),
    ("home.recentlyPlayed", Section::Albums(AlbumOrder::Recent)),
    ("home.recentlyAdded", Section::Albums(AlbumOrder::Newest)),
    ("home.mostPlayed", Section::Albums(AlbumOrder::Frequent)),
    (
        "settings.displaySettings.homeSections.moreFromArtist",
        Section::MoreFromArtist,
    ),
    ("home.artists", Section::Artists),
    (
        "settings.displaySettings.homeSections.songsByGenre",
        Section::SongsByGenre,
    ),
    ("home.randomSongs", Section::RandomSongs),
    ("home.yourPlaylists", Section::Playlists),
    ("home.starredAlbums", Section::Albums(AlbumOrder::Starred)),
    ("home.random", Section::Albums(AlbumOrder::Random)),
    ("home.starredSongs", Section::StarredSongs),
    ("home.podcasts", Section::Podcasts),
    ("home.internetRadioStations", Section::Radio),
];

pub(super) fn available(key: &str, prefs: &Appearance) -> bool {
    match key {
        "home.podcasts" => prefs.podcasts,
        "home.internetRadioStations" => prefs.radio,
        _ => true,
    }
}

impl Rustio {
    pub(super) fn open_list(&mut self, query: Query, title: &str) {
        self.nav.list(query, self.t(title).to_owned(), None);
    }
    pub(super) fn album(&mut self, a: &Album) {
        self.favorites
            .entry((ItemKind::Album, a.id.clone()))
            .or_insert(a.starred);
        self.nav
            .list(Query::Album(a.id.clone()), a.title.clone(), a.cover.clone());
    }
    fn section(&mut self, ui: &mut Ui, title: &str, query: Query) {
        let label = self.t(title).to_owned();
        if self.section_header(ui, &label) {
            self.open_list(query, title);
        }
    }

    fn section_header(&self, ui: &mut Ui, title: &str) -> bool {
        let r = row(ui, 48.);
        let w = ui
            .painter()
            .layout_no_wrap(self.t("shared.seeAll").into(), font(15., true), MUTED)
            .size()
            .x
            .min(r.width() * 0.35);
        label(ui, part(r, 0., w + 10.), title, 23., true, WHITE);
        center(
            ui,
            part(r, r.width() - w, 0.),
            self.t("shared.seeAll"),
            15.,
            true,
            MUTED,
        );
        let open = hit(ui, r).clicked();
        ui.add_space(6.);
        open
    }
    pub(super) fn home(&mut self, ui: &mut Ui) {
        if self.offline && action(ui, "download", self.t("library.downloadedTracks")) {
            self.open_list(Query::Downloads, "library.downloadedTracks");
        }
        let mut sections = SECTIONS;
        sections.sort_by_key(|(key, _)| {
            self.prefs
                .order
                .iter()
                .position(|k| k == key)
                .unwrap_or(usize::MAX)
        });
        for (title, section) in sections {
            if self.prefs.hidden.contains(title) || !available(title, &self.prefs.appearance) {
                continue;
            }
            let (key, caption, target) = match section {
                Section::Shortcuts => {
                    self.home_shortcuts(ui);
                    continue;
                }
                Section::Playlists => {
                    if let Some(entries) = self.listing(Query::Playlists)
                        && (!entries.playlists.is_empty() || self.prefs.appearance.show_empty)
                    {
                        self.section(ui, title, Query::Playlists);
                        if entries.playlists.is_empty() {
                            self.message(ui, "shared.noData");
                        } else {
                            self.playlist_rows(ui, &entries, "", None);
                        }
                    }
                    continue;
                }
                Section::Artists => {
                    self.home_artists(ui, title);
                    continue;
                }
                Section::Podcasts | Section::Radio => {
                    self.home_media(ui, title, matches!(section, Section::Podcasts));
                    continue;
                }
                Section::RandomSongs | Section::StarredSongs | Section::SongsByGenre => {
                    let (key, caption, target) = match section {
                        Section::SongsByGenre => {
                            let genre = self
                                .account
                                .history
                                .iter()
                                .find(|t| !t.spoken() && !t.genre.is_empty())
                                .map(|t| t.genre.clone())
                                .or_else(|| {
                                    let data = self.listing(Query::Genres)?;
                                    data.genres.first().map(|g| g.name.clone())
                                });
                            let Some(genre) = genre else {
                                continue;
                            };
                            (
                                Query::Genre(genre.clone()),
                                self.t("home.songsByGenre").replace("{{genre}}", &genre),
                                genre,
                            )
                        }
                        Section::StarredSongs => (
                            Query::Favorites,
                            self.t(title).to_owned(),
                            self.t("favorites.title").to_owned(),
                        ),
                        _ => (
                            Query::Random,
                            self.t(title).to_owned(),
                            self.t(title).to_owned(),
                        ),
                    };
                    if let Some(data) = self.listing(key.clone())
                        && (!data.music.tracks.is_empty() || self.prefs.appearance.show_empty)
                    {
                        if self.section_header(ui, &caption) {
                            self.nav.list(key, target, None);
                        }
                        if data.music.tracks.is_empty() {
                            self.message(ui, "shared.noData");
                        } else {
                            ui.push_id(("home-tracks", title), |ui| {
                                self.track_rows(ui, &data.music.tracks, &caption, Some(6))
                            });
                        }
                    }
                    continue;
                }
                Section::MoreFromArtist => {
                    let artist = self
                        .account
                        .history
                        .iter()
                        .find(|t| !t.spoken() && !t.artist_id.is_empty() && !t.artist.is_empty())
                        .map(|t| (t.artist_id.clone(), t.artist.clone(), None))
                        .or_else(|| {
                            let data = self.listing(Query::Artists)?;
                            let artist = data
                                .music
                                .artists
                                .iter()
                                .find(|a| !a.id.is_empty() && !a.name.is_empty())?;
                            Some((artist.id.clone(), artist.name.clone(), artist.cover.clone()))
                        });
                    let Some((id, name, cover)) = artist else {
                        continue;
                    };
                    (
                        Query::Artist(id),
                        self.t("home.moreFromArtist").replace("{{artist}}", &name),
                        (name, cover),
                    )
                }
                Section::Albums(order) => (
                    Query::Albums(order),
                    self.t(title).to_owned(),
                    (self.t(title).to_owned(), None),
                ),
            };
            let Some(data) = self.listing(key.clone()) else {
                if key == Query::Albums(AlbumOrder::Random) {
                    self.loading(ui, &key);
                }
                continue;
            };
            if data.music.albums.is_empty() && !self.prefs.appearance.show_empty {
                continue;
            }
            if self.section_header(ui, &caption) {
                self.nav.list(key, target.0, target.1);
            }
            if data.music.albums.is_empty() {
                self.message(ui, "shared.noData");
                continue;
            }
            let r = row(ui, 226.);
            horizontal(ui, r, title, |ui| {
                for a in data.music.albums.iter().take(16) {
                    let (slot, response) = ui.allocate_exact_size(vec2(128., 214.), Sense::click());
                    if ui.is_rect_visible(slot) {
                        self.art(
                            ui,
                            Rect::from_min_size(slot.min, Vec2::splat(128.)),
                            a.cover.as_deref(),
                            "disc-3",
                        );
                        label(
                            ui,
                            Rect::from_min_size(slot.min + vec2(0., 148.), vec2(128., 24.)),
                            &a.title,
                            16.,
                            true,
                            WHITE,
                        );
                        label(
                            ui,
                            Rect::from_min_size(slot.min + vec2(0., 174.), vec2(128., 24.)),
                            &a.artist,
                            15.,
                            false,
                            MUTED,
                        );
                    }
                    if response.clicked() {
                        self.album(a);
                    }
                    ui.add_space(22.);
                }
            });
            ui.add_space(14.);
        }
        if action(ui, "settings", self.t("home.customize.music.title")) {
            self.nav.push(Page::Preferences("appearance"));
        }
    }

    fn home_artists(&mut self, ui: &mut Ui, title: &str) {
        let Some(data) = self.listing(Query::Artists) else {
            return;
        };
        let artists = &data.music.artists;
        if artists.is_empty() && !self.prefs.appearance.show_empty {
            return;
        }
        self.section(ui, title, Query::Artists);
        if artists.is_empty() {
            self.message(ui, "shared.noData");
            return;
        }
        // Keep the sample stable while scrolling without shuffling a large library.
        let sample = ui.data_mut(|d| {
            d.get_temp_mut_or_insert_with(ui.id().with(("home-artists", artists.len())), || {
                rand::seq::index::sample(
                    &mut rand::thread_rng(),
                    artists.len(),
                    artists.len().min(16),
                )
                .into_vec()
            })
            .clone()
        });
        let r = row(ui, 198.);
        horizontal(ui, r, title, |ui| {
            for index in sample {
                let artist = &artists[index];
                let (slot, response) = ui.allocate_exact_size(vec2(128., 178.), Sense::click());
                if ui.is_rect_visible(slot) {
                    self.art(
                        ui,
                        Rect::from_min_size(slot.min, Vec2::splat(128.)),
                        artist.cover.as_deref(),
                        "users",
                    );
                    center(
                        ui,
                        Rect::from_min_size(slot.min + vec2(0., 143.), vec2(128., 24.)),
                        &artist.name,
                        16.,
                        true,
                        WHITE,
                    );
                }
                if response.clicked() {
                    self.favorites
                        .entry((ItemKind::Artist, artist.id.clone()))
                        .or_insert(artist.starred);
                    self.nav.list(
                        Query::Artist(artist.id.clone()),
                        artist.name.clone(),
                        artist.cover.clone(),
                    );
                }
                ui.add_space(22.);
            }
        });
    }

    fn home_media(&mut self, ui: &mut Ui, title: &str, podcasts: bool) {
        // Only use subscriptions, saved stations and the active music server.
        // Taddy, Radio Browser, RSS and third-party logos stay off the home feed.
        let query = if podcasts {
            Query::Podcasts
        } else {
            Query::Stations
        };
        let data = self.listing(query);
        let cached = if podcasts {
            !self.account.subscriptions.is_empty() || !self.account.feeds.is_empty()
        } else {
            !self.account.stations.is_empty()
        };
        if !cached
            && (data.is_none()
                || data.as_ref().is_some_and(|d| d.len() == 0) && !self.prefs.appearance.show_empty)
        {
            return;
        }
        if self.section_header(ui, self.t(title)) {
            self.nav.push(if podcasts {
                Page::Podcasts
            } else {
                Page::Radio
            });
        }
        if podcasts {
            let feeds = data
                .as_ref()
                .map_or(self.account.feeds.as_slice(), |d| d.podcasts.as_slice());
            let shows = self
                .account
                .subscriptions
                .iter()
                .map(|s| (s, true))
                .chain(feeds.iter().map(|s| (s, false)))
                .take(4)
                .map(|(s, taddy)| (s.clone(), taddy))
                .collect::<Vec<_>>();
            if shows.is_empty() {
                self.message(ui, "shared.noData");
            }
            for (show, taddy) in shows {
                if self.media_row(ui, &show.title, &show.author, None, "podcast") {
                    self.nav
                        .list(Query::Episodes(show.id, taddy), show.title, None);
                }
            }
        } else {
            let stations = data
                .as_ref()
                .map_or(self.account.stations.as_slice(), |d| d.stations.as_slice());
            let stations = stations.iter().take(4).cloned().collect::<Vec<_>>();
            if stations.is_empty() {
                self.message(ui, "shared.noData");
            }
            for station in stations {
                if self.media_row(ui, &station.name, "", None, "radio") {
                    self.play_station(&station);
                }
            }
        }
    }

    fn remember_shortcut(&mut self) {
        let Page::List(key, title, cover) = self.nav.page() else {
            return;
        };
        let shortcut = match key {
            Query::Album(id) => Shortcut::Album {
                id: id.clone(),
                title: title.clone(),
                cover: cover.clone(),
            },
            Query::Artist(id) => Shortcut::Artist {
                id: id.clone(),
                title: title.clone(),
                cover: cover.clone(),
            },
            Query::Playlist(id) => Shortcut::Playlist(id.clone()),
            Query::Favorites => Shortcut::Favorites,
            _ => return,
        };
        let shortcuts = &mut self.account.shortcuts;
        shortcuts.retain(|entry| match (entry, &shortcut) {
            (Shortcut::Album { id: a, .. }, Shortcut::Album { id: b, .. })
            | (Shortcut::Artist { id: a, .. }, Shortcut::Artist { id: b, .. }) => a != b,
            _ => entry != &shortcut,
        });
        shortcuts.insert(0, shortcut);
        shortcuts.truncate(20);
        // play_selection persists this change with the queue.
    }

    fn home_shortcuts(&mut self, ui: &mut Ui) {
        let history = self.listing(Query::History);
        let playlists = self.listing(Query::Playlists);
        let prefs = &self.prefs.appearance;
        let max = prefs.shortcut_count();
        let favorite = (Query::Favorites, self.t("favorites.title").to_owned(), None);
        let mut shortcuts = Vec::new();
        if prefs.pin_favorites {
            shortcuts.push(favorite.clone());
        }
        for item in &self.account.shortcuts {
            let item = match item {
                Shortcut::Favorites => favorite.clone(),
                Shortcut::Album { id, title, cover } => {
                    (Query::Album(id.clone()), title.clone(), cover.clone())
                }
                Shortcut::Artist { id, title, cover } => {
                    (Query::Artist(id.clone()), title.clone(), cover.clone())
                }
                Shortcut::Playlist(id) => {
                    let Some(p) = playlists
                        .as_ref()
                        .and_then(|pl| pl.playlists.iter().find(|p| &p.id == id))
                    else {
                        continue;
                    };
                    let name = prefs
                        .split(&p.name)
                        .map_or(p.name.as_str(), |(_, name)| name);
                    (
                        Query::Playlist(id.clone()),
                        name.to_owned(),
                        p.cover.clone(),
                    )
                }
            };
            if !shortcuts.iter().any(|(q, _, _)| q == &item.0) {
                shortcuts.push(item);
            }
            if shortcuts.len() >= max {
                break;
            }
        }
        if prefs.shuffle_library {
            let index = usize::from(
                shortcuts
                    .first()
                    .is_some_and(|(key, _, _)| *key == Query::Favorites),
            );
            shortcuts.insert(
                index,
                (Query::Random, self.t("home.shuffleLibrary").into(), None),
            );
        }
        if let Some(data) = history {
            for t in &data.music.tracks {
                if shortcuts.len() >= max {
                    break;
                }
                let key = Query::Album(t.album_id.clone());
                if !t.album_id.is_empty() && !shortcuts.iter().any(|(q, _, _)| q == &key) {
                    shortcuts.push((key, t.album.clone(), t.cover.clone()));
                }
            }
        }
        if !shortcuts.iter().any(|(q, _, _)| *q == Query::Favorites) {
            shortcuts.push(favorite);
        }
        if let Some(data) = playlists {
            for p in &data.playlists {
                if shortcuts.len() >= max {
                    break;
                }
                let key = Query::Playlist(p.id.clone());
                if !shortcuts.iter().any(|(q, _, _)| q == &key) {
                    let title = prefs
                        .split(&p.name)
                        .map_or(p.name.as_str(), |(_, name)| name);
                    shortcuts.push((key, title.into(), p.cover.clone()));
                }
            }
        }
        shortcuts.truncate(max);
        for chunk in shortcuts.chunks(2) {
            let r = row(ui, 64.);
            let w = (r.width() - 14.) / 2.;
            for (i, (query, title, cover)) in chunk.iter().enumerate() {
                let slot =
                    Rect::from_min_size(r.min + vec2(i as f32 * (w + 14.), 0.), vec2(w, 64.));
                ui.painter().rect_filled(slot, 6, Color32::from_gray(51));
                self.art(
                    ui,
                    rect(slot.left_center() + vec2(32., 0.), 64.),
                    cover.as_deref(),
                    match query {
                        Query::Favorites => "heart-filled",
                        Query::Random => "shuffle",
                        Query::Playlist(_) => "list-music",
                        Query::Artist(_) => "users",
                        _ => "music",
                    },
                );
                let mut job = text::LayoutJob::simple(
                    title.clone(),
                    font(15., true),
                    WHITE,
                    (w - 78.).max(20.),
                );
                job.wrap.max_rows = 2;
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    slot.left_center() + vec2(72., -galley.size().y / 2.),
                    galley,
                    WHITE,
                );
                if hit(ui, slot).clicked() {
                    if *query == Query::Random {
                        self.shuffle_library();
                    } else {
                        self.nav.list(query.clone(), title, cover.clone());
                    }
                }
            }
            ui.add_space(14.);
        }
    }

    pub(super) fn message(&self, ui: &mut Ui, key: &str) {
        let r = row(ui, 70.);
        center(ui, r, self.t(key), 15., false, MUTED);
    }

    fn media_row(
        &mut self,
        ui: &mut Ui,
        title: &str,
        subtitle: &str,
        id: Option<&str>,
        name: &str,
    ) -> bool {
        let side = 76.;
        let r = row(ui, side + 16.);
        if !ui.is_rect_visible(r) {
            return false;
        }
        self.art(
            ui,
            rect(r.left_center() + vec2(side / 2., 0.), side),
            id,
            name,
        );
        let text = part(r, side + 16., 0.);
        label(
            ui,
            text.translate(vec2(0., if subtitle.is_empty() { 0. } else { -12. })),
            title,
            18.,
            false,
            WHITE,
        );
        if !subtitle.is_empty() {
            label(
                ui,
                text.translate(vec2(0., 14.)),
                subtitle,
                15.,
                false,
                MUTED,
            );
        }
        hit(ui, r).clicked()
    }

    fn playlist_rows(&mut self, ui: &mut Ui, data: &Listing, filter: &str, folder: Option<&str>) {
        let entries = if folder.is_some() || !filter.is_empty() {
            data.playlists.iter().map(PlaylistRow::Playlist).collect()
        } else {
            self.prefs.appearance.grouped(&data.playlists)
        };
        for entry in entries {
            let p = match entry {
                PlaylistRow::Folder(name, count) => {
                    if self.media_row(
                        ui,
                        name,
                        &self.item_count("playlist", count as u64),
                        None,
                        "folder",
                    ) {
                        self.nav
                            .list(Query::PlaylistFolder(name.to_lowercase()), name, None);
                    }
                    continue;
                }
                PlaylistRow::Playlist(p) => p,
            };
            let name = if let Some(folder) = folder {
                let Some((prefix, title)) = self.prefs.appearance.split(&p.name) else {
                    continue;
                };
                if prefix.to_lowercase() != folder {
                    continue;
                }
                title
            } else {
                p.name.as_str()
            };
            if !name.to_lowercase().contains(filter) {
                continue;
            }
            let info = format!(
                "{} · {} · {}",
                self.t("create.playlistTitle"),
                p.count,
                p.owner
            );
            if self.media_row(
                ui,
                name,
                info.trim_end_matches([' ', '·']),
                p.cover.as_deref(),
                "list-music",
            ) {
                self.nav.list(
                    Query::Playlist(p.id.clone()),
                    name.to_owned(),
                    p.cover.clone(),
                );
            }
        }
    }

    fn collections(&mut self, ui: &mut Ui, data: &Listing, filter: &str) {
        for a in &data.music.artists {
            if a.name.to_lowercase().contains(filter)
                && self.media_row(
                    ui,
                    &a.name,
                    &a.count.to_string(),
                    a.cover.as_deref(),
                    "users",
                )
            {
                self.favorites
                    .entry((ItemKind::Artist, a.id.clone()))
                    .or_insert(a.starred);
                self.nav
                    .list(Query::Artist(a.id.clone()), a.name.clone(), a.cover.clone());
            }
        }
        for a in &data.music.albums {
            if !filter.is_empty()
                && !a.title.to_lowercase().contains(filter)
                && !a.artist.to_lowercase().contains(filter)
            {
                continue;
            }
            if self.media_row(ui, &a.title, &a.artist, a.cover.as_deref(), "disc-3") {
                self.album(a);
            }
        }
    }

    pub(super) fn search_page(&mut self, ui: &mut Ui) {
        let r = row(ui, 52.);
        ui.painter().rect_filled(r, 6, WHITE);
        icon(ui, r.left_center() + vec2(24., 0.), "search", 24., MUTED);
        let response = input(
            ui,
            part(r, 48., 38.),
            &mut self.nav.search,
            self.strings.t("search.inputPlaceholder"),
            false,
            true,
        );
        if response.changed() {
            self.nav.search_due = Some(Instant::now() + Duration::from_millis(280));
            self.ctx.request_repaint_after(Duration::from_millis(290));
        }
        if !self.nav.search.is_empty()
            && icon_button(
                ui,
                rect(r.right_center() - vec2(20., 0.), 36.),
                "x",
                20.,
                INK,
            )
        {
            self.nav.search.clear();
            self.nav.query.clear();
        }
        ui.add_space(16.);
        if !self.nav.query.is_empty() {
            let q = Query::Search(self.nav.query.clone());
            if let Some(data) = self.listing(q.clone()) {
                if data.len() == 0 {
                    self.message(ui, "shared.noData");
                }
                self.track_rows(ui, &data.music.tracks, &self.nav.query.clone(), None);
                self.collections(ui, &data, "");
                if !matches!(self.nav.page(), Page::Search) {
                    self.remember_search();
                }
            } else {
                self.loading(ui, &q);
            }
            return;
        }
        if !self.account.searches.is_empty() {
            if action(ui, "trash", self.t("search.clearRecentSearches")) {
                self.account.searches.clear();
                self.persist();
            }
            for s in &self.account.searches {
                if action(ui, "history", s) {
                    self.nav.search = s.clone();
                    self.nav.query = s.clone();
                }
            }
        }
        use crate::catalog::GenreOrder;
        let data = self.listing(Query::Genres);
        let genres = data.as_ref().map_or(&[][..], |v| v.genres.as_slice());
        let sort_id = ui.make_persistent_id("genre-order");
        let (order, descending) = ui
            .data(|d| d.get_temp::<(GenreOrder, bool)>(sort_id))
            .filter(|(order, _)| order.available(genres))
            .unwrap_or_default();
        let title = |field| {
            self.t(match field {
                GenreOrder::Name => "shared.sort.alphabetical",
                GenreOrder::Songs => "shared.sort.songCount",
                GenreOrder::Albums => "shared.sort.albumCount",
            })
        };
        let direction = if descending { "arrow-down" } else { "arrow-up" };
        let r = row(ui, 52.);
        let sort_width = (ui
            .painter()
            .layout_no_wrap(title(order).into(), font(16., true), WHITE)
            .size()
            .x
            + 24.)
            .min(r.width() * 0.52);
        label(
            ui,
            part(r, 0., sort_width + 6.),
            self.t("search.exploreGenres"),
            20.,
            true,
            WHITE,
        );
        let sort = part(r, r.width() - sort_width, 0.);
        icon(
            ui,
            sort.left_center() + vec2(10., 0.),
            direction,
            18.,
            WHITE,
        );
        center(ui, part(sort, 24., 0.), title(order), 16., true, WHITE);
        if hit(ui, sort).clicked() || Popup::is_id_open(ui.ctx(), sort_id) {
            Popup::open_id(ui.ctx(), sort_id);
            let bottom = crate::audio::insets()[3];
            let sheet = Modal::new(sort_id)
                .area(Modal::default_area(sort_id).anchor(Align2::CENTER_BOTTOM, vec2(0., -bottom)))
                .frame(Frame::NONE.fill(CARD).inner_margin(20.).corner_radius(18))
                .show(ui.ctx(), |ui| {
                    ui.set_width((r.width() + 8.).min(500.));
                    let grip = row(ui, 20.);
                    ui.painter().rect_filled(
                        Rect::from_center_size(grip.center_top(), vec2(44., 4.)),
                        3,
                        MUTED,
                    );
                    ScrollArea::vertical()
                        .max_height(ui.ctx().screen_rect().height() * 0.7)
                        .show(ui, |ui| {
                            for field in [GenreOrder::Name, GenreOrder::Songs, GenreOrder::Albums] {
                                if !field.available(genres) {
                                    continue;
                                }
                                let choice = row(ui, 56.);
                                label(ui, part(choice, 16., 40.), title(field), 18., false, SOFT);
                                if field == order {
                                    icon(
                                        ui,
                                        choice.right_center() - vec2(16., 0.),
                                        direction,
                                        24.,
                                        GREEN,
                                    );
                                }
                                if hit(ui, choice).clicked() {
                                    ui.data_mut(|d| {
                                        d.insert_temp(
                                            sort_id,
                                            (field, field == order && !descending),
                                        )
                                    });
                                    ui.close();
                                }
                            }
                        });
                });
            if sheet.should_close() {
                Popup::close_id(ui.ctx(), sort_id);
            }
        }
        if data.is_none() {
            self.loading(ui, &Query::Genres);
            return;
        }
        if genres.is_empty() {
            self.message(ui, "shared.noData");
            return;
        }
        let genres = order.sorted(genres, descending);
        let columns = (ui.available_width() / 144.).floor().clamp(1., 4.) as usize;
        let grid = row(ui, genres.len().div_ceil(columns) as f32 * 132.);
        let width = (grid.width() + 16.) / columns as f32 - 16.;
        let first = ((ui.clip_rect().top() - grid.top()) / 132.).floor() as usize;
        let last = ((ui.clip_rect().bottom() - grid.top()) / 132.).ceil() as usize;
        for (index, genre) in genres
            .iter()
            .enumerate()
            .take(last * columns)
            .skip(first * columns)
        {
            let position = grid.min
                + vec2(
                    (index % columns) as f32 * (width + 16.),
                    (index / columns) as f32 * 132. + 4.,
                );
            let tile = Rect::from_min_size(position, vec2(width, 116.));
            ui.painter().rect_filled(tile, 6, CARD);
            let inside = tile.shrink(if width < 160. { 10. } else { 16. });
            let mut job = egui::text::LayoutJob::simple(
                genre.name.clone(),
                font(18., true),
                WHITE,
                inside.width(),
            );
            job.wrap.max_rows = 2;
            ui.painter()
                .galley(inside.min, ui.painter().layout_job(job), WHITE);
            let songs = genre.songs.map(|n| self.item_count("song", n));
            let albums = genre.albums.map(|n| self.item_count("album", n));
            let detail = match (songs, albums) {
                (Some(s), Some(a)) => format!("{s} • {a}"),
                (Some(s), None) | (None, Some(s)) => s,
                _ => String::new(),
            };
            if !detail.is_empty() {
                let mut job =
                    egui::text::LayoutJob::simple(detail, font(14., false), MUTED, inside.width());
                job.wrap.max_rows = 2;
                let text = ui.painter().layout_job(job);
                ui.painter()
                    .galley(inside.left_bottom() - vec2(0., text.size().y), text, MUTED);
            }
            if hit(ui, tile).clicked() {
                self.nav
                    .list(Query::Genre(genre.name.clone()), &genre.name, None);
            }
        }
    }

    fn remember_search(&mut self) {
        if self.nav.query.is_empty() {
            return;
        }
        self.account.searches.retain(|s| s != &self.nav.query);
        self.account.searches.truncate(9);
        self.account.searches.insert(0, self.nav.query.clone());
        self.persist();
    }

    pub(super) fn track_rows(
        &mut self,
        ui: &mut Ui,
        tracks: &[Track],
        source: &str,
        limit: Option<usize>,
    ) {
        let count = tracks.len().min(limit.unwrap_or(usize::MAX));
        if count == 0 {
            return;
        }
        let album = matches!(self.nav.page(), Page::List(Query::Album(_), ..));
        let height = if album { 64. } else { 76. };
        let all = row(ui, height * count as f32);
        let first = (((ui.clip_rect().top() - all.top()) / height).floor() as usize).min(count);
        let end = (((ui.clip_rect().bottom() - all.top()) / height).ceil() as usize).min(count);
        for (i, t) in tracks.iter().enumerate().take(end).skip(first) {
            ui.push_id(("track", i), |ui| {
                let r = Rect::from_min_size(
                    all.min + vec2(0., height * i as f32),
                    vec2(all.width(), height),
                );
                let swipe_id = ui.id().with(("track-swipe", &t.id));
                let (dx, fired) = super::queue::swipe(ui, r, swipe_id, false, self.swipe_action(t));
                if fired {
                    self.handle_swipe(t.clone());
                    return;
                }
                let r = r.translate(vec2(dx, 0.));
                if !album {
                    self.art(
                        ui,
                        rect(r.left_center() + vec2(30., 0.), 60.),
                        t.cover.as_deref(),
                        "music",
                    );
                }
                let active = self.account.queue.current().is_some_and(|x| x.id == t.id);
                let text = part(r, if album { 0. } else { 74. }, 64.);
                label(
                    ui,
                    text.translate(vec2(0., -12.)),
                    &t.title,
                    17.,
                    false,
                    if active { GREEN } else { WHITE },
                );
                let info = if t.duration > 0 && !album {
                    format!("{} · {}", t.artist, clock(t.duration))
                } else {
                    t.artist.clone()
                };
                label(ui, text.translate(vec2(0., 12.)), &info, 14., false, MUTED);
                if self.starred(ItemKind::Track, &t.id, t.starred) {
                    icon(
                        ui,
                        r.right_center() - vec2(52., 0.),
                        "heart-filled",
                        20.,
                        GREEN,
                    );
                } else if self.downloaded(t) {
                    icon(
                        ui,
                        r.right_center() - vec2(52., 0.),
                        "circle-check",
                        18.,
                        GREEN,
                    );
                }
                if icon_button(
                    ui,
                    rect(r.right_center() - vec2(12., 0.), 40.),
                    "ellipsis-vertical",
                    23.,
                    SOFT,
                ) {
                    let sheet = match self.nav.page() {
                        Page::List(Query::Playlist(id), _, _) => {
                            let occurrence = tracks[..i].iter().filter(|x| x.id == t.id).count();
                            let original =
                                self.pages
                                    .peek(&Query::Playlist(id.clone()))
                                    .and_then(|list| {
                                        list.music
                                            .tracks
                                            .iter()
                                            .enumerate()
                                            .filter(|(_, x)| x.id == t.id)
                                            .nth(occurrence)
                                    });
                            if let Some((at, _)) = original {
                                Sheet::PlaylistTrack(t.clone(), id.clone(), at)
                            } else {
                                Sheet::Track(t.clone(), None)
                            }
                        }
                        _ => Sheet::Track(t.clone(), None),
                    };
                    self.nav.open(sheet);
                }
                if hit(ui, part(r, 0., 38.)).clicked() {
                    if *self.nav.page() == Page::Search {
                        self.remember_search();
                    }
                    self.remember_shortcut();
                    self.play_selection(
                        tracks,
                        i,
                        (!source.is_empty()).then(|| source.into()),
                        None,
                    );
                }
            });
        }
    }

    pub(super) fn audiobooks(&mut self, ui: &mut Ui) {
        if self.prefs.appearance.audiobooks && self.login.profile.source == Source::Jellyfin {
            let title = self.t("home.tabs.audiobooks").to_owned();
            self.list_page(ui, &Query::Audiobooks, &title, None);
        }
    }

    pub(super) fn list_page(&mut self, ui: &mut Ui, key: &Query, title: &str, cover: Option<&str>) {
        if let Query::PlaylistFolder(folder) = key {
            if let Some(data) = self.listing(Query::Playlists) {
                self.playlist_rows(ui, &data, "", Some(folder));
            } else {
                self.loading(ui, &Query::Playlists);
            }
            return;
        }
        let Some(data) = self.listing(key.clone()) else {
            self.loading(ui, key);
            return;
        };
        let tracks = &data.music.tracks;
        if matches!(
            key,
            Query::Album(_)
                | Query::Playlist(_)
                | Query::Favorites
                | Query::Artist(_)
                | Query::Episodes(..)
        ) {
            let album = matches!(key, Query::Album(_));
            if album {
                ui.add_space(10.);
            }
            let side = (ui.available_width() * 0.69).min(290.);
            let r = row(ui, side + 16.);
            self.art(
                ui,
                rect(r.center(), side),
                cover.or_else(|| tracks.first()?.cover.as_deref()),
                match key {
                    Query::Artist(_) => "users",
                    Query::Favorites => "heart-filled",
                    _ => "disc-3",
                },
            );
            ui.add_space(12.);
            let mut job = text::LayoutJob::simple(
                title.into(),
                font(if album { 30. } else { 24. }, true),
                WHITE,
                ui.available_width(),
            );
            job.wrap.max_rows = 3;
            let title_text = ui.painter().layout_job(job);
            let r = row(ui, title_text.size().y + 8.);
            ui.painter().galley(r.min, title_text, WHITE);
            if let Some(track) = tracks.first().filter(|_| matches!(key, Query::Album(_))) {
                let r = row(ui, 48.);
                let avatar = self.pages.peek(&Query::Artists).and_then(|list| {
                    list.music
                        .artists
                        .iter()
                        .find(|artist| artist.id == track.artist_id)?
                        .cover
                        .clone()
                });
                self.art(
                    ui,
                    rect(r.left_center() + vec2(17., 0.), 32.),
                    avatar.as_deref(),
                    "users",
                );
                label(ui, part(r, 48., 0.), &track.artist, 16., true, WHITE);
                if hit(ui, r).clicked() && !track.artist_id.is_empty() {
                    self.nav.list(
                        Query::Artist(track.artist_id.clone()),
                        track.artist.clone(),
                        None,
                    );
                }
                let mut details = self.t("albums.typeAlbum").to_owned();
                if track.year > 0 {
                    details.push_str(&format!(" • {}", track.year));
                }
                let r = row(ui, 32.);
                label(ui, r, &details, 16., false, MUTED);
            }
        }
        if data.len() == 0 {
            self.message(
                ui,
                if *key == Query::Downloads {
                    "offlineDownloads.empty"
                } else {
                    "shared.noData"
                },
            );
        }
        if data.len() > 8 && !matches!(key, Query::Episodes(..) | Query::Album(_)) {
            field(
                ui,
                &mut self.nav.filter,
                self.strings.t("shared.search"),
                false,
            );
            ui.add_space(10.);
        }
        let filter = self.nav.filter.trim().to_lowercase();
        let filtered;
        let list = if filter.is_empty() {
            tracks.as_slice()
        } else {
            filtered = crate::library::search(tracks, &filter);
            &filtered
        };
        let r = row(ui, 70.);
        if let Query::Album(id) | Query::Artist(id) = key {
            let kind = if matches!(key, Query::Album(_)) {
                ItemKind::Album
            } else {
                ItemKind::Artist
            };
            let liked = self.starred(kind, id, false);
            if icon_button(
                ui,
                rect(r.left_center() + vec2(16., 0.), 42.),
                if liked { "heart-filled" } else { "heart" },
                27.,
                if liked { GREEN } else { WHITE },
            ) {
                self.star(kind, id.clone(), false);
            }
        }
        if let Query::Playlist(id) = key
            && icon_button(
                ui,
                rect(r.left_center() + vec2(16., 0.), 42.),
                "trash",
                24.,
                SOFT,
            )
        {
            self.nav.open(Sheet::DeletePlaylist(id.clone()));
        }
        if !list.is_empty() && *key != Query::Audiobooks {
            if self.login.profile.source != Source::Local
                && *key != Query::Downloads
                && !matches!(key, Query::Episodes(..))
                && icon_button(
                    ui,
                    rect(r.left_center() + vec2(68., 0.), 44.),
                    "download",
                    22.,
                    SOFT,
                )
            {
                self.download_collection(list);
            }
            if icon_button(
                ui,
                rect(r.right_center() - vec2(94., 0.), 46.),
                "shuffle",
                25.,
                GREEN,
            ) {
                let i = rand::Rng::gen_range(&mut rand::thread_rng(), 0..list.len());
                self.remember_shortcut();
                self.play_selection(list, i, Some(title.to_owned()), Some(true));
            }
            let play = rect(r.right_center() - vec2(28., 0.), 56.);
            ui.painter().circle_filled(play.center(), 28., GREEN);
            if icon_button(ui, play, "play-filled", 26., INK) {
                self.remember_shortcut();
                self.play_selection(list, 0, Some(title.into()), Some(false));
            }
        }
        self.collections(ui, &data, &filter);
        self.playlist_rows(ui, &data, &filter, None);
        if matches!(key, Query::Episodes(..) | Query::Audiobooks) {
            self.episode_rows(ui, list, title);
        } else {
            self.track_rows(ui, list, title, None);
        }
        if data.more {
            if self.pending.contains_key(key) {
                self.loading(ui, key);
            } else if action(ui, "plus", self.t("shared.seeMore")) {
                self.fetch(key.clone(), data.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Playlist;
    use std::sync::Arc;

    fn labels(app: &mut Rustio, page: &Page) -> Vec<String> {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(460., 1200.))),
            ..Default::default()
        };
        app.ctx
            .clone()
            .run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| match page {
                    Page::Home => app.home(ui),
                    Page::Library => app.library_page(ui, false),
                    Page::List(key, title, _) => app.list_page(ui, key, title, None),
                    _ => panic!(),
                });
            })
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn home_shortcut_limit_includes_shuffle_and_favorites_and_keeps_recent_order() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "en");
        app.pages.put(Query::History, Arc::default());
        app.pages.put(Query::Playlists, Arc::default());
        app.prefs
            .hidden
            .extend(SECTIONS.iter().skip(1).map(|(key, _)| key.to_string()));
        app.prefs.appearance.shortcuts = 2;
        for title in ["first", "second", "first"] {
            app.nav.list(Query::Album(title.to_owned()), title, None);
            app.remember_shortcut();
            app.nav.back();
        }
        assert_eq!(app.account.shortcuts.len(), 2);
        let pinned = labels(&mut app, &Page::Home);
        assert_eq!(&pinned[..2], ["Favorites", "Shuffle library"]);
        app.prefs.appearance.pin_favorites = false;
        let shuffled = labels(&mut app, &Page::Home);
        assert_eq!(&shuffled[..2], ["Shuffle library", "first"]);
        app.prefs.appearance.shuffle_library = false;
        let recent = labels(&mut app, &Page::Home);
        assert_eq!(&recent[..2], ["first", "second"]);
        assert!(
            !recent
                .iter()
                .any(|t| t == "Shuffle library" || t == "Favorites")
        );
    }

    #[test]
    fn grouping_is_derived_in_the_library_and_in_the_playlist_browser() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "en");
        let playlists = ["Rock | 1", "rock | 2", "Mix"]
            .map(|name| Playlist {
                name: name.into(),
                ..Default::default()
            })
            .to_vec();
        app.pages.put(Query::Favorites, Arc::default());
        app.pages.put(
            Query::Playlists,
            Arc::new(Listing {
                playlists,
                ..Default::default()
            }),
        );
        app.prefs.appearance.detect_folders = true;
        app.prefs.appearance.separator = " | ".into();
        let list = Page::List(Query::Playlists, "Playlists".into(), None);
        for page in [&Page::Library, &list] {
            let folders = labels(&mut app, page);
            assert!(folders.iter().any(|s| s == "Rock"));
            assert!(!folders.iter().any(|s| s == "Rock | 1"));
        }
        let folder = Page::List(Query::PlaylistFolder("rock".into()), "Rock".into(), None);
        let songs = labels(&mut app, &folder);
        assert!(songs.iter().any(|s| s == "1") && songs.iter().any(|s| s == "2"));
        assert!(!songs.iter().any(|s| s == "Mix"));
        app.prefs.appearance.detect_folders = false;
        assert!(labels(&mut app, &list).iter().any(|s| s == "Rock | 1"));
    }

    #[test]
    fn home_only_requests_account_sources_when_their_sections_are_enabled() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "en");
        app.catalog = Some(crate::catalog::Catalog {
            client: None,
            files: crate::library::Library::local(root.path(), root.path()),
            tracks: Arc::default(),
            downloads: Arc::default(),
        });
        app.prefs.hidden.extend(
            SECTIONS
                .iter()
                .filter(|(_, kind)| !matches!(kind, Section::Radio | Section::Podcasts))
                .map(|(key, _)| key.to_string()),
        );
        app.account.subscriptions.push(crate::backend::Podcast {
            id: "a".into(),
            title: "Subscribed".into(),
            ..Default::default()
        });
        app.account.stations.push(crate::backend::Station {
            name: "Saved station".into(),
            ..Default::default()
        });
        app.prefs.appearance.podcasts = false;
        app.prefs.appearance.radio = false;
        let hidden = labels(&mut app, &Page::Home);
        assert!(app.pending.is_empty());
        assert!(
            !hidden
                .iter()
                .any(|label| label == "Subscribed" || label == "Saved station")
        );
        app.prefs.appearance.podcasts = true;
        app.prefs.appearance.radio = true;
        let shown = labels(&mut app, &Page::Home);
        assert!(shown.iter().any(|label| label == "Subscribed"));
        assert!(shown.iter().any(|label| label == "Saved station"));
        assert_eq!(app.pending.len(), 2);
        assert!(
            app.pending.contains_key(&Query::Stations)
                && app.pending.contains_key(&Query::Podcasts)
        );
    }

    #[test]
    fn artist_and_genre_sections_follow_recent_music_and_respect_empty_preference() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "en");
        app.prefs.hidden.extend(
            SECTIONS
                .iter()
                .filter(|(_, kind)| {
                    !matches!(
                        kind,
                        Section::SongsByGenre
                            | Section::MoreFromArtist
                            | Section::StarredSongs
                            | Section::Artists
                    )
                })
                .map(|(key, _)| key.to_string()),
        );
        app.account.history.push(Track {
            artist: "Artist".into(),
            artist_id: "a".into(),
            genre: "Jazz".into(),
            ..Default::default()
        });
        for key in [
            Query::Genre("Jazz".into()),
            Query::Artist("a".into()),
            Query::Favorites,
            Query::Artists,
        ] {
            app.pages.put(key, Arc::default());
        }
        let shown = labels(&mut app, &Page::Home);
        for title in [
            "Jazz songs",
            "More from Artist",
            "Your favorite songs",
            "Artists",
        ] {
            assert!(shown.iter().any(|label| label == title), "{title}");
        }
        app.prefs.appearance.show_empty = false;
        let hidden = labels(&mut app, &Page::Home);
        assert_eq!(hidden, ["Customize your home"]);
    }
}
