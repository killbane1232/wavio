use super::*;
use crate::appearance::PlaylistRow;
use crate::backend::{Album, Artist, Playlist};

enum Entry<'a> {
    Link(Page, &'static str, String),
    Playlist(&'a Playlist),
    PlaylistFolder(&'a str, usize),
    Artist(&'a Artist),
    Album(&'a Album),
    Station(usize),
    Podcast(usize),
}

impl Rustio {
    pub(super) fn library_page(&mut self, ui: &mut Ui, searching: bool) {
        if searching {
            field(
                ui,
                &mut self.nav.filter,
                self.strings.t("library.search.inputPlaceholder"),
                false,
            );
            ui.add_space(14.);
        } else {
            let r = row(ui, 38.);
            horizontal(ui, r, "library-filters", |ui| {
                for (key, title) in [
                    (Query::Playlists, "profile.playlists"),
                    (
                        Query::Albums(AlbumOrder::Alphabetical),
                        "library.allAlbumsSubtitle",
                    ),
                    (Query::Artists, "library.allArtistsSubtitle"),
                    (Query::Downloads, "library.downloadedTracks"),
                    (Query::Favorites, "favorites.title"),
                ] {
                    if chip(ui, self.t(title), false) {
                        self.open_list(key, title);
                    }
                }
                if self.prefs.appearance.podcasts && chip(ui, self.t("home.tabs.podcasts"), false) {
                    self.nav.push(Page::Podcasts);
                }
                if self.prefs.appearance.audiobooks
                    && self.login.profile.source == Source::Jellyfin
                    && chip(ui, self.t("home.tabs.audiobooks"), false)
                {
                    self.nav.push(Page::Audiobooks);
                }
            });
            let r = row(ui, 58.);
            if icon_button(
                ui,
                rect(r.left_center() + vec2(10., 0.), 38.),
                if self.nav.reverse {
                    "arrow-down"
                } else {
                    "arrow-up"
                },
                20.,
                WHITE,
            ) {
                self.nav.reverse = !self.nav.reverse;
            }
            label(
                ui,
                part(r, 27., 40.),
                self.t("shared.sort.addedAt"),
                16.,
                true,
                WHITE,
            );
            if icon_button(
                ui,
                rect(r.right_center() - vec2(12., 0.), 40.),
                if self.nav.grid { "list" } else { "layout-grid" },
                20.,
                WHITE,
            ) {
                self.nav.grid = !self.nav.grid;
            }
        }
        let favorites = self.listing(Query::Favorites);

        let playlists = self.listing(Query::Playlists);
        let mut entries = vec![];
        if !searching {
            let count = favorites
                .as_ref()
                .map(|f| self.song_count(f.music.tracks.len()))
                .unwrap_or_default();
            let downloaded = self.catalog.as_ref().map_or(0, |c| c.downloads.len());
            for (key, title, icon, info) in [
                (
                    Query::Favorites,
                    "favorites.favorite_tracks",
                    "heart-filled",
                    count,
                ),
                (
                    Query::Artists,
                    "library.allArtists",
                    "users",
                    self.t("library.allArtistsSubtitle").into(),
                ),
                (
                    Query::Albums(AlbumOrder::Alphabetical),
                    "library.allAlbums",
                    "library-big",
                    self.t("library.allAlbumsSubtitle").into(),
                ),
                (
                    Query::Tracks,
                    "library.allTracks",
                    "audio-lines",
                    String::new(),
                ),
                (
                    Query::Downloads,
                    "library.downloadedTracks",
                    "download",
                    self.song_count(downloaded),
                ),
            ] {
                if key != Query::Downloads || downloaded > 0 {
                    entries.push(Entry::Link(
                        Page::List(key, self.t(title).into(), None),
                        icon,
                        info,
                    ));
                }
            }
            if self.client().is_none() {
                entries.push(Entry::Link(
                    Page::Folders(String::new()),
                    "folder",
                    String::new(),
                ));
            }
        }
        let fixed = entries.len();
        let filter = if searching {
            self.nav.filter.trim().to_lowercase()
        } else {
            String::new()
        };
        let include = |s: &str| filter.is_empty() || s.to_lowercase().contains(&filter);
        if let Some(p) = &playlists {
            if searching || !self.prefs.appearance.detect_folders {
                entries.extend(
                    p.playlists
                        .iter()
                        .filter(|p| include(&p.name))
                        .map(Entry::Playlist),
                );
            } else {
                entries.extend(self.prefs.appearance.grouped(&p.playlists).into_iter().map(
                    |row| match row {
                        PlaylistRow::Folder(name, count) => Entry::PlaylistFolder(name, count),
                        PlaylistRow::Playlist(p) => Entry::Playlist(p),
                    },
                ));
            }
        }
        if let Some(f) = &favorites {
            entries.extend(
                f.music
                    .artists
                    .iter()
                    .filter(|a| include(&a.name))
                    .map(Entry::Artist),
            );
            entries.extend(
                f.music
                    .albums
                    .iter()
                    .filter(|a| include(&a.title) || include(&a.artist))
                    .map(Entry::Album),
            );
        }
        entries.extend(
            self.account
                .stations
                .iter()
                .enumerate()
                .filter(|(_, s)| self.prefs.appearance.radio && include(&s.name))
                .map(|(i, _)| Entry::Station(i)),
        );
        entries.extend(
            self.account
                .subscriptions
                .iter()
                .enumerate()
                .filter(|(_, s)| self.prefs.appearance.podcasts && include(&s.title))
                .map(|(i, _)| Entry::Podcast(i)),
        );
        if self.nav.reverse {
            entries[fixed..].reverse();
        }
        if searching && entries.is_empty() && favorites.is_some() && playlists.is_some() {
            ui.add(
                Label::new(
                    RichText::new(self.t("library.search.emptyHint"))
                        .font(font(16., false))
                        .color(MUTED),
                )
                .wrap(),
            );
        }
        self.library_items(ui, &entries, self.nav.grid && !searching);
        if playlists.is_none() {
            self.loading(ui, &Query::Playlists);
        }
        if favorites.is_none() {
            self.loading(ui, &Query::Favorites);
        }
    }

    fn library_items(&mut self, ui: &mut Ui, entries: &[Entry<'_>], grid: bool) {
        // Keep the 16 dp gutter and the 3–5 columns of mobile/utils/grid.ts.
        let columns = if grid {
            (ui.available_width() / 160.).floor().clamp(3., 5.) as usize
        } else {
            1
        };
        let pitch = (ui.available_width() + 16.) / columns as f32;
        let width = pitch - 16.;
        let height = if grid { width + 72. } else { 92. };
        let area = row(ui, entries.len().div_ceil(columns) as f32 * height);
        let first = ((ui.clip_rect().top() - area.top()) / height).floor() as usize * columns;
        let end = ((ui.clip_rect().bottom() - area.top()) / height).ceil() as usize * columns;
        for (i, entry) in entries.iter().enumerate().take(end).skip(first) {
            let r = Rect::from_min_size(
                area.min + vec2((i % columns) as f32 * pitch, (i / columns) as f32 * height),
                vec2(width, height),
            );
            let (title, subtitle, cover, fallback) = match entry {
                Entry::Link(page, icon, info) => {
                    let label = if let Page::List(_, name, _) = page {
                        name.clone()
                    } else {
                        self.t("shared.filters.folders").into()
                    };
                    (label, info.clone(), None, *icon)
                }
                Entry::PlaylistFolder(name, count) => (
                    (*name).into(),
                    self.item_count("playlist", *count as u64),
                    None,
                    "folder",
                ),
                Entry::Playlist(p) => (
                    p.name.clone(),
                    format!(
                        "{} · {}",
                        self.t("create.playlistTitle"),
                        self.song_count(p.count)
                    ),
                    p.cover.clone(),
                    "list-music",
                ),
                Entry::Album(a) => (a.title.clone(), a.artist.clone(), a.cover.clone(), "disc-3"),
                Entry::Artist(a) => (
                    a.name.clone(),
                    self.item_count("album", a.count as u64),
                    a.cover.clone(),
                    "users",
                ),
                Entry::Station(index) => {
                    let s = &self.account.stations[*index];
                    (
                        s.name.clone(),
                        self.t("home.tabs.internetRadioStations").into(),
                        s.image.as_ref().map(|url| format!("taddy-cover:{url}")),
                        "radio",
                    )
                }
                Entry::Podcast(index) => {
                    let s = &self.account.subscriptions[*index];
                    (
                        s.title.clone(),
                        s.author.clone(),
                        s.cover.as_ref().map(|url| format!("taddy-cover:{url}")),
                        "podcast",
                    )
                }
            };
            let (art, text) = if grid {
                (
                    Rect::from_min_size(r.min, Vec2::splat(width)),
                    Rect::from_min_size(r.min + vec2(0., width + 8.), vec2(width, 22.)),
                )
            } else {
                let shift = if subtitle.is_empty() { 0. } else { -12. };
                (
                    rect(r.left_center() + vec2(38., 0.), 76.),
                    part(r, 92., 0.).translate(vec2(0., shift)),
                )
            };
            self.art(ui, art, cover.as_deref(), fallback);
            label(ui, text, &title, if grid { 15. } else { 18. }, grid, WHITE);
            if !subtitle.is_empty() {
                label(
                    ui,
                    text.translate(vec2(0., if grid { 22. } else { 26. })),
                    &subtitle,
                    if grid { 13. } else { 15. },
                    false,
                    MUTED,
                );
            }
            if ui
                .interact(r, ui.id().with(("library", i)), Sense::click())
                .clicked()
            {
                match entry {
                    Entry::Link(page, ..) => self.nav.push(page.clone()),
                    Entry::PlaylistFolder(name, _) => {
                        self.nav
                            .list(Query::PlaylistFolder(name.to_lowercase()), *name, None)
                    }
                    Entry::Playlist(p) => {
                        self.nav.list(Query::Playlist(p.id.clone()), title, cover)
                    }
                    Entry::Album(a) => self.album(a),
                    Entry::Artist(a) => {
                        self.favorites
                            .entry((ItemKind::Artist, a.id.clone()))
                            .or_insert(a.starred);
                        self.nav.list(Query::Artist(a.id.clone()), title, cover);
                    }
                    Entry::Station(i) => self.play_station(&self.account.stations[*i].clone()),
                    Entry::Podcast(i) => self.nav.list(
                        Query::Episodes(self.account.subscriptions[*i].id.clone(), true),
                        title,
                        cover,
                    ),
                }
            }
        }
    }
}
