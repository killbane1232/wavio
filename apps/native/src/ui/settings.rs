use super::*;
use crate::resources::{LANGUAGES, Strings};
use std::sync::{Arc, Weak};

const GROUPS: [(&str, &str, &[&str]); 8] = [
    (
        "playback",
        "audio-lines",
        &["settings.menu.playback.description"],
    ),
    (
        "library",
        "library",
        &[
            "servers.title",
            "settings.integrations.audiomuse.features.refreshAction",
        ],
    ),
    (
        "downloads",
        "download",
        &["settings.menu.downloads.description"],
    ),
    (
        "appearance",
        "palette",
        &["settings.menu.appearance.description"],
    ),
    (
        "podcasts",
        "podcast",
        &["settings.menu.podcasts.description"],
    ),
    (
        "radio",
        "radio",
        &[
            "settings.internetRadioStationsSettings.enabledLabel",
            "create.internetRadioStationTitle",
        ],
    ),
    (
        "storage",
        "hard-drive",
        &["settings.menu.storage.description"],
    ),
    (
        "updates",
        "refresh-cw",
        &["settings.menu.updates.description"],
    ),
];

pub(super) fn settings_link(ui: &mut Ui, name: &str, title: &str, description: &str) -> bool {
    let width = (ui.available_width() - 84.).max(40.);
    let title = ui
        .painter()
        .layout(title.into(), font(18., false), WHITE, width);
    let note = ui
        .painter()
        .layout(description.into(), font(14., false), MUTED, width);
    let height = title.size().y + 4. + note.size().y;
    let r = row(ui, 36. + height);
    let response = hit(ui, r);
    if response.hovered() {
        ui.painter().rect_filled(r, 8, INK);
    }
    let start = r.left_top() + vec2(48., 18.);
    icon(ui, r.left_center() + vec2(16., 0.), name, 24., WHITE);
    icon(
        ui,
        r.right_center() - vec2(10., 0.),
        "chevron-right",
        20.,
        SOFT,
    );
    ui.painter()
        .galley(start + vec2(0., title.size().y + 4.), note, MUTED);
    ui.painter().galley(start, title, WHITE);
    response.clicked()
}

pub(super) fn info(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).font(font(14., false)).color(MUTED)).wrap());
    ui.add_space(10.);
}

pub(super) fn section_title(ui: &mut Ui, title: &str) {
    ui.add_space(12.);
    let text = ui
        .painter()
        .layout(title.into(), font(18., true), WHITE, ui.available_width());
    let r = row(ui, text.size().y + 14.);
    ui.painter().galley(r.min + vec2(0., 7.), text, WHITE);
}

pub(super) fn ordered_sections(order: &[String]) -> Vec<&'static str> {
    let mut keys: Vec<_> = super::browse::SECTIONS
        .iter()
        .map(|(key, _)| *key)
        .collect();
    keys.sort_by_key(|key| order.iter().position(|k| k == key).unwrap_or(usize::MAX));
    keys
}

#[derive(Clone)]
struct Usage {
    downloads: Weak<Vec<Track>>,
    bytes: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clear {
    Cache,
    History,
    Searches,
}

impl Rustio {
    pub(super) fn settings(&mut self, ui: &mut Ui, page: &Page) {
        let changed = match page {
            Page::Settings => {
                for (group, name, keys) in GROUPS {
                    if group == "downloads" && self.login.profile.source == Source::Local
                        || group == "radio" && !self.prefs.appearance.radio
                        || group == "podcasts" && !self.prefs.appearance.podcasts
                    {
                        continue;
                    }
                    let keys = if group == "library" && self.client().is_none() {
                        &[
                            "servers.title",
                            "settings.musicLibrarySettings.scanMusicLibraryLabel",
                            "shared.filters.folders",
                        ][..]
                    } else {
                        keys
                    };
                    let description = if group == "updates"
                        && let Some(release) = self.updates.available()
                    {
                        self.t("update.title")
                            .replace("{{version}}", &release.version)
                    } else {
                        keys.iter()
                            .map(|k| self.t(k))
                            .collect::<Vec<_>>()
                            .join(" · ")
                    };
                    if settings_link(
                        ui,
                        name,
                        self.t(&format!("settings.menu.{group}.title")),
                        &description,
                    ) {
                        self.nav.push(Page::Preferences(group));
                        return;
                    }
                }
                if action(ui, "log-out", self.t("shared.sidebar.logout")) {
                    self.logout();
                }
                false
            }
            Page::Servers => {
                self.server_list(ui);
                false
            }
            Page::Language => {
                for (locale, name) in LANGUAGES {
                    if action(
                        ui,
                        if locale == self.prefs.language {
                            "check"
                        } else {
                            "languages"
                        },
                        name,
                    ) {
                        self.prefs.language = locale.into();
                        self.strings = Strings::new(locale);
                        self.save_prefs();
                        self.nav.back();
                        return;
                    }
                }
                false
            }
            Page::Preferences("playback") => self.playback_settings(ui),
            Page::Preferences("appearance") => self.appearance_settings(ui),
            Page::Preferences("library") => {
                if action(ui, "server", self.t("servers.title")) {
                    self.nav.push(Page::Servers);
                }
                info(ui, &self.login.profile.label());
                let local = self.client().is_none();
                let refresh = if local {
                    "settings.musicLibrarySettings.scanMusicLibraryLabel"
                } else {
                    "settings.integrations.audiomuse.features.refreshAction"
                };
                if action(ui, "refresh-cw", self.t(refresh)) {
                    self.rescan();
                }
                if local {
                    if let Some(c) = &self.catalog {
                        info(ui, &self.song_count(c.tracks.len()));
                    }
                    if action(ui, "folder", self.t("shared.filters.folders")) {
                        self.nav.push(Page::Folders(String::new()));
                    }
                }
                false
            }
            Page::Preferences("downloads") => self.offline_settings(ui),
            Page::Preferences("updates") => self.update_settings(ui),
            Page::Preferences("podcasts") => {
                let status = if self.account.taddy_key.is_empty() {
                    "settings.podcastSettings.statuses.inactive"
                } else {
                    "settings.podcastSettings.statuses.active"
                };
                if settings_link(ui, "podcast", "Taddy", self.t(status)) {
                    self.nav.open(Sheet::Taddy);
                }
                info(
                    ui,
                    self.t("settings.podcastSettings.configurePodcastsDescription"),
                );
                if action(ui, "rss", self.t("create.podcastChannelTitle")) {
                    self.nav.open(Sheet::NewPodcast);
                }
                if action(ui, "headphones", self.t("home.tabs.podcasts")) {
                    self.nav.push(Page::Podcasts);
                }
                false
            }
            Page::Preferences("radio") => {
                let changed = toggle(
                    ui,
                    self.strings
                        .t("settings.internetRadioStationsSettings.enabledLabel"),
                    &mut self.prefs.radio,
                );
                if action(ui, "plus", self.t("create.internetRadioStationTitle")) {
                    self.nav.open(Sheet::NewStation);
                }
                if action(ui, "radio", self.t("home.tabs.internetRadioStations")) {
                    self.nav.push(Page::Radio);
                }
                changed
            }
            Page::Preferences("storage") => {
                self.storage_settings(ui);
                false
            }
            _ => false,
        };
        if changed {
            self.save_prefs();
        }
    }

    pub(super) fn song_count(&self, count: usize) -> String {
        self.item_count("song", count as u64)
    }

    pub(super) fn item_count(&self, key: &str, count: u64) -> String {
        let form = match self.prefs.language.as_str() {
            "zh-CN" => "other",
            "ru" if count % 10 == 1 && count % 100 != 11 => "one",
            "ru" | "pl"
                if (2..=4).contains(&(count % 10)) && !(12..=14).contains(&(count % 100)) =>
            {
                "few"
            }
            "fr" | "pt-BR" if count == 0 => "one",
            _ if count == 1 => "one",
            "ru" | "pl" => "many",
            _ => "other",
        };
        self.t(&format!("shared.{key}Count_{form}"))
            .replace("{{count}}", &count.to_string())
    }

    pub(super) fn download_usage(&mut self, ui: &mut Ui) {
        let Some(c) = self.catalog.as_ref() else {
            return;
        };
        let files = c.files.clone();
        let tracks = c.downloads.clone();
        let id = Id::new("settings-download-bytes");
        let downloads = Arc::downgrade(&tracks);
        let mut detail = self.song_count(tracks.len());
        if let Some(usage) = ui
            .data(|d| d.get_temp::<Usage>(id))
            .filter(|u| u.downloads.ptr_eq(&downloads))
        {
            if let Some(bytes) = usage.bytes {
                let (key, unit) = if bytes >= 1024 * 1024 * 1024 {
                    (
                        "settings.offlineSettings.trackCacheBudgetGb",
                        1024. * 1024. * 1024.,
                    )
                } else {
                    ("settings.offlineSettings.trackCacheBudgetMb", 1024. * 1024.)
                };
                let size = self
                    .t(key)
                    .replace("{{size}}", &format!("{:.1}", bytes as f64 / unit));
                detail.push_str(" · ");
                detail.push_str(&size);
            }
        } else if !tracks.is_empty() {
            ui.data_mut(|d| {
                d.insert_temp(
                    id,
                    Usage {
                        downloads: downloads.clone(),
                        bytes: None,
                    },
                )
            });
            self.jobs.run(
                Group::Browse,
                move || {
                    tracks
                        .iter()
                        .filter_map(|t| {
                            let stream = files.stream(t)?;
                            let file = url::Url::parse(&stream.url).ok()?.to_file_path().ok()?;
                            std::fs::metadata(file).ok().map(|m| m.len())
                        })
                        .sum::<u64>()
                },
                move |app, bytes| {
                    if app
                        .catalog
                        .as_ref()
                        .is_some_and(|c| downloads.ptr_eq(&Arc::downgrade(&c.downloads)))
                    {
                        app.ctx.data_mut(|d| {
                            d.insert_temp(
                                id,
                                Usage {
                                    downloads,
                                    bytes: Some(bytes),
                                },
                            )
                        });
                    }
                },
            );
        }
        if settings_link(ui, "download", self.t("library.downloadedTracks"), &detail) {
            self.nav.list(
                Query::Downloads,
                self.t("library.downloadedTracks").to_owned(),
                None,
            );
        }
    }

    fn clear_setting(&mut self, target: Clear) {
        match target {
            Clear::Cache => {
                self.clear_pages();
                self.covers = Default::default();
                self.lyrics = None;
                self.tell(self.t("settings.cacheSettings.successMessage").to_owned());
            }
            Clear::History => {
                self.account.history.clear();
                self.account.shortcuts.clear();
                self.invalidate(&Query::History);
                self.invalidate(&Query::Albums(AlbumOrder::Recent));
                self.persist();
                self.tell(self.t("queue.clearedHistoryMessage").to_owned());
            }
            Clear::Searches => {
                self.account.searches.clear();
                self.persist();
                self.tell(
                    self.t("settings.contentSettings.recentSearchesSuccessMessage")
                        .to_owned(),
                );
            }
        }
    }

    fn storage_settings(&mut self, ui: &mut Ui) {
        self.download_usage(ui);
        let id = ui.id().with((
            "settings-clear",
            self.catalog.as_ref().map(|c| c.files.scope()),
        ));
        let pending = ui.data(|d| d.get_temp::<Clear>(id));
        for (target, name, title, question) in [
            (
                Clear::Cache,
                "refresh-cw",
                "settings.cacheSettings.label",
                "settings.cacheSettings.confirmTitle",
            ),
            (
                Clear::History,
                "history",
                "queue.clearHistory",
                "queue.clearHistoryConfirmTitle",
            ),
            (
                Clear::Searches,
                "search",
                "settings.contentSettings.recentSearchesLabel",
                "settings.contentSettings.recentSearchesConfirmTitle",
            ),
        ] {
            if target == Clear::History && self.account.history.is_empty()
                || target == Clear::Searches && self.account.searches.is_empty()
            {
                continue;
            }
            if action(ui, name, self.t(title)) {
                ui.data_mut(|d| d.insert_temp(id, target));
            }
            if target == Clear::Cache {
                info(ui, self.t("settings.cacheSettings.description"));
            }
            if pending == Some(target) {
                info(ui, self.t(question));
                let confirm = row(ui, 46.);
                let half = confirm.width() / 2. + 6.;
                let cancel = part(confirm, 0., half);
                let clear = part(confirm, half, 0.);
                ui.painter()
                    .rect_stroke(cancel, 22, (1., SOFT), StrokeKind::Inside);
                ui.painter().rect_filled(clear, 22, GREEN);
                center(ui, cancel, self.t("shared.cancel"), 16., true, WHITE);
                center(ui, clear, self.t("shared.clear"), 16., true, INK);
                let accepted = hit(ui, clear).clicked();
                if accepted || hit(ui, cancel).clicked() {
                    ui.data_mut(|d| d.remove::<Clear>(id));
                    if accepted {
                        self.clear_setting(target);
                    }
                }
                ui.add_space(12.);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_render_on_compact_screens_in_all_languages() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Rustio::new(ctx.clone(), folder.path().into(), "ru");
        app.account.history.push(Track::default());
        app.account.searches.push("test".into());
        assert_eq!(app.song_count(22), "22 трека");
        assert_eq!(app.song_count(12), "12 треков");
        assert_eq!(app.song_count(21), "21 трек");
        for (locale, _) in LANGUAGES {
            app.prefs.language = locale.into();
            app.strings = Strings::new(locale);
            for n in [0, 1, 2, 5, 11, 12, 21, 22] {
                assert!(app.song_count(n).contains(&n.to_string()));
            }
            for page in [Page::Settings]
                .into_iter()
                .chain(GROUPS.map(|(group, _, _)| Page::Preferences(group)))
            {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 600.))),
                    ..Default::default()
                };
                let frame = ctx.run(input, |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(272.);
                        ScrollArea::vertical().show(ui, |ui| app.settings(ui, &page));
                    });
                });
                assert!(
                    frame
                        .shapes
                        .iter()
                        .any(|s| matches!(s.shape, Shape::Text(_))),
                    "{locale} {page:?}"
                );
            }
        }
    }

    #[test]
    fn home_order_ignores_stale_keys_and_duplicates() {
        let order = [
            "home.mostPlayed",
            "unknown",
            "home.random",
            "home.mostPlayed",
        ]
        .map(String::from);
        let keys = ordered_sections(&order);
        assert_eq!(keys.len(), super::super::browse::SECTIONS.len());
        assert_eq!(keys[..2], ["home.mostPlayed", "home.random"]);
        assert_eq!(keys[2], "settings.displaySettings.homeSections.recentPlays");
    }

    #[test]
    fn cache_and_recent_activity_have_separate_clear_actions() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), folder.path().into(), "ru");
        app.account.history.push(Track::default());
        app.account.searches.push("test".into());
        app.pages.put(Query::History, Arc::new(Listing::default()));
        app.clear_setting(Clear::Cache);
        assert!(app.pages.is_empty());
        assert_eq!(app.account.history.len(), 1);
        assert_eq!(app.account.searches.len(), 1);
        app.clear_setting(Clear::Searches);
        assert!(app.account.searches.is_empty());
        assert_eq!(app.account.history.len(), 1);
        app.clear_setting(Clear::History);
        assert!(app.account.history.is_empty());
    }
}
