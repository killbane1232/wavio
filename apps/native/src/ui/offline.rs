use super::settings::{info, section_title, settings_link};
use super::*;
use crate::offline::{Change, Settings, own_playlist};
use crate::resources::Strings;
use std::path::PathBuf;

fn text(s: &Strings, key: &str) -> String {
    s.t(&format!("settings.offlineSettings.{key}")).to_owned()
}

fn label_for(s: &Strings, key: &str) -> String {
    text(s, &format!("{key}Label"))
}
fn note_for(s: &Strings, key: &str) -> String {
    text(s, &format!("{key}Description"))
}

fn fold(ui: &mut Ui, title: &str, detail: &str, key: &str) -> bool {
    let id = ui.id().with(("download-fold", key));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default();
    if settings_link(
        ui,
        if open { "chevron-down" } else { "list" },
        title,
        detail,
    ) {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    open
}

fn choice<T: PartialEq + Clone>(
    ui: &mut Ui,
    s: &Strings,
    key: &str,
    selected: &mut T,
    options: &[T],
    caption: impl Fn(&T) -> String,
) {
    let id = ui.id().with(("download-choice", key));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default();
    if settings_link(
        ui,
        "chevrons-up-down",
        &label_for(s, key),
        &caption(selected),
    ) {
        open = !open;
    }
    if open {
        info(ui, &note_for(s, key));
        for value in options {
            if action(
                ui,
                if selected == value {
                    "check"
                } else {
                    "chevron-right"
                },
                &caption(value),
            ) {
                selected.clone_from(value);
                open = false;
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, open));
}

fn switch(ui: &mut Ui, s: &Strings, key: &str, enabled: &mut bool) -> bool {
    super::appearance::setting(ui, s, &format!("offlineSettings.{key}"), enabled)
}

fn rule(ui: &mut Ui, s: &Strings, key: &str, value: &mut bool) -> bool {
    let id = ui.id().with(("confirm-off", key));
    let mut next = *value;
    if switch(ui, s, key, &mut next) {
        if next {
            *value = true;
            return true;
        }
        ui.data_mut(|d| d.insert_temp(id, true));
    }
    if *value && ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default() {
        info(
            ui,
            &text(
                s,
                if key == "extendedOffline" {
                    "extendedOfflineDisableConfirmTitle"
                } else {
                    "autoDownloadDisableConfirmTitle"
                },
            ),
        );
        info(ui, &text(s, &format!("{key}DisableConfirmDescription")));
        if action(ui, "trash", s.t("shared.delete")) {
            ui.data_mut(|d| d.remove::<bool>(id));
            *value = false;
            return true;
        }
        if action(ui, "x", s.t("shared.cancel")) {
            ui.data_mut(|d| d.remove::<bool>(id));
        }
    }
    false
}

fn size(s: &Strings, mb: u64) -> String {
    if mb >= 1000 {
        text(s, "trackCacheBudgetGb").replace("{{size}}", &format!("{:.1}", mb as f64 / 1000.))
    } else {
        text(s, "trackCacheBudgetMb").replace("{{size}}", &mb.to_string())
    }
}

fn describe_change(s: &Strings, entry: &Change) -> String {
    let (key, id) = match entry {
        Change::Star(_, id, on) => (if *on { "star" } else { "unstar" }, id),
        Change::Rate(id, value) => {
            return format!(
                "{} · {id}",
                s.t("pendingChanges.actions.setRating")
                    .replace("{{rating}}", &value.to_string())
            );
        }
        Change::Scrobble(id, _) => ("scrobble", id),
        Change::Add(id, _) => ("playlistAddSongs_one", id),
        Change::Remove(id, ..) => ("playlistRemoveSongs_one", id),
        Change::Delete(id) => ("playlistDelete", id),
    };
    format!(
        "{} · {id}",
        s.t(&format!("pendingChanges.actions.{key}"))
            .replace("{{count}}", "1")
    )
}

impl Rustio {
    fn playlist_rules(&mut self, ui: &mut Ui) -> bool {
        if !fold(
            ui,
            &label_for(&self.strings, "autoDownloadChoosePlaylists"),
            &note_for(&self.strings, "autoDownloadChoosePlaylists"),
            "playlists",
        ) {
            return false;
        }
        info(
            ui,
            &text(&self.strings, "autoDownloadPlaylistsSheetDescription"),
        );
        let Some(data) = self.listing(Query::Playlists) else {
            self.loading(ui, &Query::Playlists);
            return false;
        };
        let user = self
            .client()
            .map_or("", |client| client.username())
            .to_owned();
        let mut changed = false;
        let mut found = false;
        for p in &data.playlists {
            if !own_playlist(p, &user) {
                continue;
            }
            found = true;
            let rules = &mut self.account.offline;
            let mut selected = rules.included(p);
            if toggle(ui, &p.name, &mut selected) {
                rules.playlist_overrides.insert(p.id.clone(), selected);
                changed = true;
            }
        }
        if !found {
            info(ui, &text(&self.strings, "autoDownloadPlaylistsEmpty"));
        }
        changed
    }

    fn automatic_downloads(&mut self, ui: &mut Ui) {
        let s = &self.strings;
        section_title(ui, &text(s, "autoDownloadsTitle"));
        info(ui, &text(s, "autoDownloadsDescription"));
        let rules = &mut self.account.offline;
        let mut changed = rule(ui, s, "autoDownloadLikedSongs", &mut rules.songs);
        changed |= rule(ui, s, "autoDownloadLikedAlbums", &mut rules.albums);
        changed |= rule(ui, s, "autoDownloadPlaylists", &mut rules.playlists);
        if rules.playlists {
            changed |= self.playlist_rules(ui);
        }
        let s = &self.strings;
        let rules = &mut self.account.offline;
        changed |= rule(ui, s, "extendedOffline", &mut rules.library);
        let excluded = &mut rules.excluded;
        if !excluded.is_empty()
            && fold(
                ui,
                &label_for(s, "autoDownloadExclusions"),
                &text(s, "autoDownloadExclusionsSheetDescription"),
                "excluded",
            )
        {
            if action(ui, "plus", &text(s, "autoDownloadIncludeAll")) {
                excluded.clear();
                changed = true;
            }
            excluded.retain(|_, name| {
                let include = action(ui, "plus", name);
                changed |= include;
                !include
            });
        }
        if changed {
            self.account.offline.cleanup = true;
            self.resync_downloads();
            self.persist();
        }
    }

    fn location(&mut self, ui: &mut Ui, prefs: &mut Settings) {
        let title = label_for(&self.strings, "downloadLocation");
        let internal = text(&self.strings, "downloadLocationAppStorage");
        let description = prefs
            .location
            .as_ref()
            .map_or_else(|| internal.clone(), |p| p.display().to_string());
        if !fold(ui, &title, &description, "folders") {
            return;
        }
        info(ui, &note_for(&self.strings, "downloadLocation"));
        if action(ui, "hard-drive", &internal) {
            prefs.location = None;
        }
        let mut picked = None;
        #[cfg(target_os = "android")]
        {
            for path in crate::platform::download_dirs() {
                if action(ui, "folder", &path.display().to_string()) {
                    picked = Some(path);
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            use super::login::{Folders, default_directory};
            let id = ui.id().with("choose-download-folder");
            if action(ui, "folder", &text(&self.strings, "downloadLocationPick")) {
                self.list_directories(
                    id,
                    prefs
                        .location
                        .clone()
                        .unwrap_or_else(|| PathBuf::from(default_directory())),
                );
            }
            if let Some(folder) = ui.data(|d| d.get_temp::<Folders>(id)) {
                info(ui, &folder.path.display().to_string());
                if let Some(parent) = folder.path.parent()
                    && action(ui, "arrow-up", "..")
                {
                    self.list_directories(id, parent.into());
                }
                match &folder.children {
                    Some(Ok(names)) => {
                        ScrollArea::vertical()
                            .id_salt(("download-folders", &folder.path))
                            .max_height(210.)
                            .show_rows(ui, 54., names.len(), |ui, range| {
                                for i in range {
                                    if action(ui, "folder", &names[i]) {
                                        self.list_directories(id, folder.path.join(&names[i]));
                                    }
                                }
                            });
                        if button(ui, self.t("shared.done")) {
                            picked = Some(folder.path);
                            ui.data_mut(|d| d.remove::<Folders>(id));
                        }
                    }
                    Some(Err(message)) => info(ui, message),
                    None => {
                        ui.spinner();
                    }
                }
                if action(ui, "x", self.t("shared.cancel")) {
                    ui.data_mut(|d| d.remove::<Folders>(id));
                }
            }
        }
        if let Some(path) = picked {
            self.select_download_folder(path);
        }
    }

    fn select_download_folder(&mut self, dir: PathBuf) {
        self.jobs.run(
            Group::Browse,
            move || {
                let path = dir.canonicalize().ok()?;
                if !path.is_absolute() || !path.is_dir() {
                    return None;
                }
                tempfile::NamedTempFile::new_in(&path).ok()?;
                Some(path)
            },
            |app, result| {
                let Some(path) = result else {
                    app.tell(text(&app.strings, "downloadLocationUnwritable"));
                    return;
                };
                let prefs = &mut app.prefs.downloads;
                if !prefs.folders.contains(&path) {
                    prefs.folders.push(path.clone());
                }
                prefs.location = Some(path);
                app.save_prefs();
                app.configure_downloads();
                app.refresh_downloads();
            },
        );
    }

    fn pending_changes(&mut self, ui: &mut Ui) {
        let s = &self.strings;
        let pending = &mut self.account.offline.pending;
        if pending.is_empty()
            || !fold(
                ui,
                &format!("{} · {}", s.t("pendingChanges.title"), pending.len()),
                s.t("pendingChanges.autoSyncHint"),
                "pending",
            )
        {
            return;
        }
        ScrollArea::vertical()
            .id_salt("pending-changes")
            .max_height(250.)
            .show_rows(ui, 54., pending.len(), |ui, range| {
                for i in range {
                    let area = row(ui, 54.);
                    label(
                        ui,
                        area,
                        &describe_change(s, &pending[i]),
                        15.,
                        false,
                        WHITE,
                    );
                }
            });
        if self.transfers.replaying {
            ui.spinner();
            return;
        }
        if action(ui, "refresh-cw", s.t("pendingChanges.syncNow")) {
            self.transfers.next_replay = None;
            self.rescan();
        }
        let id = ui.id().with("clear-pending");
        if action(ui, "trash", self.t("pendingChanges.clearAll")) {
            ui.data_mut(|d| d.insert_temp(id, true));
        }
        if ui.data(|d| d.get_temp::<bool>(id)).unwrap_or_default() {
            info(ui, self.t("pendingChanges.clearConfirmTitle"));
            info(ui, self.t("pendingChanges.clearConfirmDescription"));
            if action(ui, "trash", self.t("shared.clear")) {
                self.account.offline.pending.clear();
                self.clear_pages();
                self.persist();
                ui.data_mut(|d| d.remove::<bool>(id));
            }
            if action(ui, "x", self.t("shared.cancel")) {
                ui.data_mut(|d| d.remove::<bool>(id));
            }
        }
    }

    fn download_state(&mut self, ui: &mut Ui) {
        let s = &self.strings;
        let state = &self.transfers;
        if state.active || state.fetching {
            ui.spinner();
        }
        let count = state.total;
        if count > 0 && !state.plan.is_empty() {
            let done = count.saturating_sub(state.plan.len() + usize::from(state.active));
            ui.add(
                ProgressBar::new(done as f32 / count as f32)
                    .fill(GREEN)
                    .text(format!("{done} / {count}")),
            );
        }
        let queued = &self.account.offline.queued;
        if self.account.offline.enabled() || !queued.is_empty() || state.failure.is_some() {
            if self.offline {
                info(ui, &text(s, "extendedOfflinePausedOffline"));
            } else if !self.prefs.downloads.allow_download(false) {
                info(ui, &text(s, "extendedOfflinePausedWifi"));
            } else if let Some(message) = &state.failure {
                info(ui, message);
            }
        }
        if !queued.is_empty()
            && fold(
                ui,
                self.t("tracks.downloadingForOffline"),
                &self.song_count(queued.len()),
                "manual",
            )
        {
            let mut selected = None;
            ScrollArea::vertical()
                .id_salt("download-queue")
                .max_height(220.)
                .show_rows(ui, 54., queued.len(), |ui, range| {
                    for i in range {
                        if action(ui, "x", &queued[i].title) {
                            selected = Some(i);
                        }
                    }
                });
            if let Some(i) = selected {
                if i == 0 && self.transfers.active {
                    self.resync_downloads();
                }
                if let Some(t) = self.account.offline.queued.remove(i) {
                    if self.transfers.retry_track.as_ref() == Some(&t.id) {
                        self.transfers.clear_retry();
                    }
                    self.downloading.remove(&t.id);
                    self.persist();
                }
            }
        }
    }

    pub(super) fn offline_settings(&mut self, ui: &mut Ui) -> bool {
        ui.push_id(self.catalog.as_ref().map(|c| c.files.scope()), |ui| {
            self.automatic_downloads(ui);
            self.download_state(ui);
        });
        let mut prefs = self.prefs.downloads.clone();
        let s = &self.strings;
        section_title(ui, &text(s, "downloadSettingsTitle"));
        switch(ui, s, "downloadsWifiOnly", &mut prefs.wifi_only);
        if self
            .client()
            .is_some_and(|c| c.kind() != crate::backend::ServerType::Jellyfin)
        {
            switch(ui, s, "streamOverLossyDownloads", &mut prefs.prefer_stream);
        }
        switch(ui, s, "trackCache", &mut prefs.cache);
        let (cached, bytes) = self.transfers.cache_stats;
        if cached > 0 {
            info(
                ui,
                &format!(
                    "{} · {}",
                    self.song_count(cached),
                    size(s, bytes.div_ceil(1_000_000))
                ),
            );
        }
        if prefs.cache {
            choice(
                ui,
                s,
                "trackCacheCount",
                &mut prefs.cache_count,
                &[3, 5, 10, 20],
                |n| self.song_count(*n),
            );
            choice(
                ui,
                s,
                "trackCacheBudget",
                &mut prefs.budget_mb,
                &[250, 500, 1000, 2000],
                |mb| size(s, *mb),
            );
            switch(ui, s, "trackCacheCellular", &mut prefs.cellular);
        }
        let clear = ui
            .add_enabled_ui(cached > 0, |ui| {
                settings_link(
                    ui,
                    "trash",
                    &label_for(s, "clearTrackCache"),
                    &note_for(s, "clearTrackCache"),
                )
            })
            .inner;
        if clear && cached > 0 {
            self.trim_prefetch(true);
        }
        let s = &self.strings;
        if self.client().is_some() {
            choice(
                ui,
                s,
                "downloadFormat",
                &mut prefs.format,
                &["raw", "flac", "opus", "mp3", "aac"].map(str::to_string),
                |v| {
                    s.t(&format!(
                        "settings.streamingSettings.streamingFormatOptions.{v}"
                    ))
                    .to_owned()
                },
            );
            if !matches!(prefs.format.as_str(), "raw" | "flac") {
                choice(
                    ui,
                    s,
                    "downloadBitRate",
                    &mut prefs.bitrate,
                    &[0, 64, 96, 128, 192, 256, 320],
                    |v| {
                        if *v == 0 {
                            s.t("settings.streamingSettings.audioQualityOriginal")
                                .to_owned()
                        } else {
                            s.t("settings.streamingSettings.audioQualityKbps")
                                .replace("{{bitrate}}", &v.to_string())
                        }
                    },
                );
            }
        }
        self.location(ui, &mut prefs);
        if self.client().is_some() {
            switch(ui, &self.strings, "autoSignOut", &mut prefs.auto_sign_out);
            switch(ui, &self.strings, "http3", &mut prefs.http3);
            if prefs.http3
                && let Some(key) = self
                    .client()
                    .and_then(|c| crate::transport::status(c.url()))
            {
                info(ui, &text(&self.strings, key));
            }
        }
        section_title(ui, &label_for(&self.strings, "manageDownloads"));
        self.download_usage(ui);
        self.import_settings(ui);
        if action(
            ui,
            "refresh-cw",
            self.t("settings.integrations.audiomuse.features.refreshAction"),
        ) {
            self.resync_downloads();
            self.refresh_downloads();
        }
        self.pending_changes(ui);
        if prefs == self.prefs.downloads {
            return false;
        }
        let previous = std::mem::replace(&mut self.prefs.downloads, prefs);
        if self.prefs.downloads.wifi_only != previous.wifi_only {
            self.resync_downloads();
        }
        if self.prefs.downloads.location != previous.location {
            self.configure_downloads();
            self.refresh_downloads();
        }
        if self.prefs.downloads.budget_mb != previous.budget_mb
            || self.prefs.downloads.cache != previous.cache
            || self.prefs.downloads.cellular != previous.cellular
        {
            self.trim_prefetch(false);
        }
        if self.prefs.downloads.cache != previous.cache
            || self.prefs.downloads.prefer_stream != previous.prefer_stream
        {
            self.sync_player(true);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::Catalog, library::Library};
    use std::sync::Arc;
    fn render(app: &mut Rustio, events: Vec<Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(350., 5600.))),
            events,
            ..Default::default()
        };
        app.ctx.clone().run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                app.settings(ui, &Page::Preferences("downloads"));
            });
        })
    }
    fn click(app: &mut Rustio, text: &str) {
        let point = render(app, vec![])
            .shapes
            .into_iter()
            .find_map(|s| match s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.pos + vec2(4., 4.)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing: {text}"));
        for pressed in [true, false] {
            render(
                app,
                vec![
                    Event::PointerMoved(point),
                    Event::PointerButton {
                        pos: point,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    }
    fn fixture(dir: &std::path::Path) -> Rustio {
        let mut app = Rustio::new(Context::default(), dir.into(), "en");
        let client=serde_json::from_value(serde_json::json!({"base":"https://server.example","kind":"navidrome","username":"fixture","credentials":{"ApiKey":"fixture"}})).unwrap();
        app.catalog = Some(Catalog {
            client: Some(client),
            files: Library::new(dir, "a"),
            tracks: Arc::default(),
            downloads: Arc::default(),
        });
        app.offline = true;
        app
    }
    #[test]
    fn offline_switches_and_selectors_persist_and_deletion_requires_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path());
        click(&mut app, "Download format");
        click(&mut app, "Opus");
        click(&mut app, "Download quality");
        click(&mut app, "192 kbps");
        click(&mut app, "Tracks to prefetch");
        let ten = app.song_count(10);
        click(&mut app, &ten);
        click(&mut app, "Prefetch storage limit");
        click(&mut app, "250 MB");
        let title = label_for(&app.strings, "downloadsWifiOnly");
        click(&mut app, &title);
        let title = label_for(&app.strings, "autoDownloadLikedSongs");
        click(&mut app, &title);
        assert!(app.account.offline.songs);
        click(&mut app, &title);
        assert!(app.account.offline.songs);
        click(&mut app, "Cancel");
        assert!(app.account.offline.songs);
        click(&mut app, &title);
        click(&mut app, "Delete");
        assert!(!app.account.offline.songs);
        let prefs = fixture(dir.path()).prefs.downloads;
        assert!(prefs.wifi_only);
        assert_eq!(prefs.format, "opus");
        assert_eq!(prefs.bitrate, 192);
        assert_eq!(prefs.cache_count, 10);
        assert_eq!(prefs.budget_mb, 250);
    }

    #[test]
    fn cancelling_a_queued_retry_clears_the_error_and_delay() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path());
        app.offline = false;
        app.download(
            Track {
                id: "failed".into(),
                title: "Retry track".into(),
                ..Default::default()
            },
            false,
        );
        app.transfers.retry_track = Some("failed".into());
        app.transfers.retry_at = Some(Instant::now() + Duration::from_secs(30));
        app.transfers.failure = Some("HTTP 200 · JSON · Subsonic 70".into());
        click(&mut app, "Downloading for offline");
        click(&mut app, "Retry track");
        assert!(app.account.offline.queued.is_empty());
        assert!(app.transfers.retry_track.is_none());
        assert!(app.transfers.retry_at.is_none());
        assert!(app.transfers.failure.is_none());
    }

    #[test]
    fn offline_all_options_are_localized_with_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = fixture(dir.path());
        app.account.offline.playlists = true;
        app.account.offline.queued.push_back(Track::default());
        app.account
            .offline
            .excluded
            .insert("x".into(), "Example".into());
        app.transfers.cache_stats = (7, 1_230_000);
        app.prefs.downloads.format = "opus".into();
        app.account
            .offline
            .pending
            .push_back(Change::Rate("z".into(), 4));
        for (locale, _) in crate::resources::LANGUAGES {
            app.prefs.language = locale.into();
            app.strings = Strings::new(locale);
            let output = render(&mut app, vec![]);
            assert!(output.shapes.iter().any(|s|matches!(&s.shape,Shape::Text(t) if t.galley.text()==label_for(&app.strings,"autoSignOut"))));
        }
    }
}
