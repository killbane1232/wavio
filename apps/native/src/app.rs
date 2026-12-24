mod images;
mod offline;
mod playback;
mod podcasts;

use crate::audio::{self, Audio, Status};
use crate::backend::{self, Client, ItemKind, Track};
use crate::catalog::{Catalog, Listing, Query};
use crate::library::Library;
use crate::resources::{self, Strings};
use crate::storage::{self, Account, Preferences, Profile, Session, Source};
use crate::worker::{Group, Workers};
use egui::Context;
use lru::LruCache;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Page {
    Folders(String),
    Home,
    Search,
    Library,
    LibrarySearch,
    Settings,
    Preferences(&'static str),
    Servers,
    Queue,
    Bookmarks,
    Player,
    Lyrics,
    Language,
    Podcasts,
    Audiobooks,
    Radio,
    List(Query, String, Option<String>),
}
#[derive(Clone)]
pub enum Sheet {
    UpdateAvailable,
    TrackInfo(Track),
    Appearance(crate::appearance::Panel),
    Playback(crate::player::Panel),
    TrackSort(Vec<&'static str>),
    Rating(Track),
    RemoveFromPlaylist(Track, String, usize),
    PlaylistTrack(Track, String, usize),
    Profile,
    Servers,
    Create,
    Track(Track, Option<usize>),
    AddToPlaylist(Track),
    NewPlaylist(Vec<Track>),
    NewStation,
    NewPodcast,
    RemovePodcast(backend::Podcast),
    RemoveStation(backend::Station),
    ClearQueue,
    DeletePlaylist(String),
    Timer,
    Speed,
    Taddy,
}
#[derive(Default)]
pub struct Login {
    pub profile: Profile,
    pub password: String,
    pub reveal: bool,
    pub remember: bool,
    pub advanced: bool,
    pub api_key: bool,
    pub busy: bool,
    pub waiting_for_access: bool,
    pub error: String,
}

pub struct Navigation {
    pub tab: usize,
    pub stacks: [Vec<Page>; 3],
    pub sheet: Option<Sheet>,
    pub fields: [String; 2],
    pub search: String,
    pub query: String,
    pub search_due: Option<Instant>,
    pub filter: String,
    pub grid: bool,
    pub reverse: bool,
    pub editing: bool,
    pub history: bool,
    pub media_search: String,
    pub media_query: String,
    pub playlist_targets: HashSet<String>,
    pub confirm_duplicates: bool,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            tab: 0,
            stacks: [vec![Page::Home], vec![Page::Search], vec![Page::Library]],
            sheet: None,
            fields: Default::default(),
            search: String::new(),
            query: String::new(),
            search_due: None,
            filter: String::new(),
            grid: false,
            reverse: false,
            editing: false,
            history: false,
            media_search: String::new(),
            media_query: String::new(),
            playlist_targets: HashSet::new(),
            confirm_duplicates: false,
        }
    }
}
impl Navigation {
    pub fn page(&self) -> &Page {
        self.stacks[self.tab].last().unwrap()
    }
    pub fn push(&mut self, page: Page) {
        self.sheet = None;
        self.filter.clear();
        self.media_search.clear();
        self.media_query.clear();
        if *self.page() != page {
            self.stacks[self.tab].push(page);
        }
    }
    pub fn list(&mut self, q: Query, title: impl Into<String>, cover: Option<String>) {
        self.push(Page::List(q, title.into(), cover));
    }
    pub fn tab(&mut self, tab: usize) {
        if self.tab == tab {
            self.stacks[tab].truncate(1);
        }
        self.tab = tab;
    }
    pub fn back(&mut self) -> bool {
        if self.sheet.take().is_some() {
            return true;
        }
        if self.stacks[self.tab].len() > 1 {
            self.stacks[self.tab].pop();
            self.filter.clear();
        } else if self.tab != 0 {
            self.tab = 0;
        } else {
            return false;
        }
        true
    }
    pub fn open(&mut self, sheet: Sheet) {
        self.playlist_targets.clear();
        self.confirm_duplicates = false;
        self.fields = Default::default();
        self.sheet = Some(sheet);
    }
}

pub struct Rustio {
    pub updates: crate::updates::State,
    pub migration: crate::migration::Import,
    pub transfers: crate::offline::Transfers,
    pub(crate) sound_state: crate::sound::State,
    pub(crate) player_ui: crate::player::State,
    pub(crate) wave: crate::waveform::State,
    pub ctx: Context,
    pub jobs: Workers,
    pub root: PathBuf,
    pub prefs: Preferences,
    pub strings: Strings,
    pub login: Login,
    pub nav: Navigation,
    pub catalog: Option<Catalog>,
    pub account: Account,
    pub audio: Audio,
    pub status: Status,
    pub loaded: bool,
    preparing: Option<playback::Preparation>,
    pub timer: Option<Instant>,
    pub speed: f32,
    pub offline: bool,
    probe: Option<Instant>,
    scrobbled: bool,
    started: bool,
    pub lyrics: Option<(String, Option<String>)>,
    pub notice: Option<(String, Instant)>,
    pub pending: HashMap<Query, u64>,
    request_id: u64,
    pub errors: HashMap<Query, String>,
    pub pages: LruCache<Query, Arc<Listing>>,
    pub downloading: HashSet<String>,
    download_refresh: playback::Refresh,
    scanning: bool,
    pub favorites: HashMap<(ItemKind, String), bool>,
    pub covers: images::Covers,
}

impl Rustio {
    pub fn new(ctx: Context, root: PathBuf, locale: &str) -> Self {
        resources::install_fonts(&ctx);
        ctx.set_visuals(egui::Visuals::dark());
        ctx.style_mut(|style| {
            style.spacing.item_spacing = egui::Vec2::ZERO;
            style.visuals.selection.bg_fill = egui::Color32::from_rgb(0, 125, 94);
        });
        let mut prefs =
            storage::read::<Preferences>(&root.join("preferences.json")).unwrap_or_default();
        if prefs.language.is_empty() {
            prefs.language = resources::language(locale).into();
        }
        crate::transport::configure(prefs.downloads.http3);
        let strings = Strings::new(&prefs.language);
        let mut login = Login::default();
        if let Some(p) = prefs.profiles.first() {
            login.profile = p.clone();
        }
        let mut app = Self {
            updates: Default::default(),
            migration: Default::default(),
            transfers: Default::default(),
            sound_state: Default::default(),
            player_ui: Default::default(),
            wave: Default::default(),
            jobs: Workers::new(ctx.clone()),
            ctx,
            root,
            prefs,
            strings,
            login,
            nav: Navigation::default(),
            catalog: None,
            account: Account::default(),
            audio: Audio::default(),
            status: Status::default(),
            loaded: false,
            preparing: None,
            timer: None,
            speed: 1.,
            offline: false,
            probe: None,
            scrobbled: false,
            started: false,
            lyrics: None,
            notice: None,
            pending: HashMap::new(),
            request_id: 0,
            errors: HashMap::new(),
            pages: LruCache::new(40.try_into().unwrap()),
            downloading: HashSet::new(),
            download_refresh: Default::default(),
            scanning: false,
            favorites: HashMap::new(),
            covers: Default::default(),
        };
        if let Some(session) = storage::read::<Session>(&app.root.join("session.json")) {
            match session {
                Session::Server(c) => {
                    let files = Library::new(&app.root, &c.scope());
                    app.enter(Some(c), files, Vec::new());
                }
                Session::Local(path) => {
                    app.login.profile.source = Source::Local;
                    app.login.profile.address = path.display().to_string();
                    app.sign_in();
                }
            }
        }
        app
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.strings.t(key)
    }
    pub fn tell(&mut self, message: impl Into<String>) {
        self.notice = Some((message.into(), Instant::now() + Duration::from_secs(4)));
    }
    pub fn client(&self) -> Option<&Client> {
        self.catalog.as_ref()?.client.as_ref()
    }
    pub fn persist(&self) {
        let Some(c) = &self.catalog else { return };
        let path = storage::account_path(&self.root, &c.files.scope());
        let cached_downloads = c.downloads.clone();
        let mut data = self.account.clone();
        self.jobs.run(
            Group::Write,
            move || {
                // Browsing a feed can resolve hundreds of short-lived stream URLs.
                // Only retain the ones required to restore saved playback.
                if !data.streams.is_empty() {
                    let ids: HashSet<_> = data
                        .queue
                        .tracks()
                        .iter()
                        .chain(&data.history)
                        .chain(data.bookmarks.iter().map(|b| &b.track))
                        .chain(data.playlists.iter().flat_map(|p| &p.tracks))
                        .chain(cached_downloads.iter())
                        .chain(data.offline.queued.iter())
                        .map(|t| t.id.as_str())
                        .collect();
                    data.streams.retain(|id, _| ids.contains(id.as_str()));
                }
                storage::write(&path, &data)
            },
            |app, result| {
                if let Err(e) = result {
                    app.tell(e.to_string());
                }
            },
        );
    }
    pub fn save_prefs(&mut self) {
        crate::transport::configure(self.prefs.downloads.http3);
        if let Err(e) = storage::write(&self.root.join("preferences.json"), &self.prefs) {
            self.tell(e.to_string());
        }
    }
    pub fn sign_in(&mut self) {
        if self.login.busy && !self.login.waiting_for_access {
            return;
        }
        if self.login.profile.source == Source::Local {
            let access = audio::local_access(!self.login.waiting_for_access);
            self.login.waiting_for_access = access.is_none();
            self.login.busy = access.is_none();
            match access {
                None => return,
                Some(false) => {
                    self.login.error = self.t("auth.login.localFoldersHelp").into();
                    return;
                }
                Some(true) => {}
            }
        }
        let profile = self.login.profile.clone();
        let password = self.login.password.clone();
        let api = self.login.api_key;
        let remember = self.login.remember;
        let root = self.root.clone();
        self.login.busy = true;
        self.login.error.clear();
        self.jobs.run(
            Group::Browse,
            move || -> Result<_, String> {
                let url = profile.address.trim();
                let user = profile.user.trim();
                if let Some(kind) = profile.source.server_type() {
                    let c = if api {
                        Client::login_api_key(kind, url, password.trim())?
                    } else {
                        Client::login(kind, url, user, &password)?
                    };
                    let files = Library::new(&root, &c.scope());
                    let saved = (remember && c.can_persist()).then(|| Session::Server(c.clone()));
                    let normalized = Profile {
                        address: c.url().into(),
                        user: c.username().into(),
                        source: profile.source,
                    };
                    Ok((Some(c), files, Vec::new(), saved, normalized))
                } else {
                    let (files, saved) = if profile.source == Source::Local {
                        let folder = PathBuf::from(url);
                        if url.is_empty() || !folder.is_absolute() {
                            return Err("Expected an absolute music folder path".into());
                        }
                        (Library::local(&root, &folder), Some(Session::Local(folder)))
                    } else {
                        (Library::webdav(&root, url, user, &password)?, None)
                    };
                    let tracks = files.scan()?;
                    Ok((None, files, tracks, saved, profile))
                }
            },
            |app, result| {
                app.login.busy = false;
                match result {
                    Ok((client, files, tracks, saved, profile)) => {
                        app.login.password.clear();
                        app.login.profile = profile.clone();
                        app.prefs.profiles.retain(|p| p != &profile);
                        app.prefs.profiles.insert(0, profile);
                        app.save_prefs();
                        if let Some(session) = saved
                            && let Err(e) = storage::write(&app.root.join("session.json"), &session)
                        {
                            app.tell(e.to_string());
                        }
                        app.enter(client, files, tracks);
                    }
                    Err(e) => app.login.error = e,
                }
            },
        );
    }
    fn enter(&mut self, client: Option<Client>, files: Library, tracks: Vec<Track>) {
        self.jobs.reset();
        self.updates = Default::default();
        self.migration = Default::default();
        self.jobs.flush_writes();
        self.audio.set_scope(&files.scope());
        self.account =
            storage::read(&storage::account_path(&self.root, &files.scope())).unwrap_or_default();
        self.catalog = Some(Catalog {
            client,
            files,
            tracks: Arc::new(tracks),
            downloads: Default::default(),
        });
        self.sound_state = Default::default();
        self.init_offline();
        self.refresh_downloads();
        self.probe = Some(Instant::now());
    }

    pub fn logout(&mut self) {
        self.save_podcast_progress(false);
        if self.account.queue.current().is_some_and(|t| t.spoken()) {
            self.persist();
        }
        let path = self.root.join("session.json");
        if let Err(e) = std::fs::remove_file(path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            self.tell(e.to_string());
        }
        self.audio.stop();
        self.preparing = None;
        self.loaded = false;
        self.timer = None;
        self.speed = 1.;
        self.status = Default::default();
        self.jobs.reset();
        self.updates = Default::default();
        self.migration = Default::default();
        self.catalog = None;
        self.nav = Navigation::default();
        self.account = Account::default();
        self.transfers = Default::default();
        self.sound_state = Default::default();
        self.wave = Default::default();
        self.player_ui = Default::default();
        self.clear_pages();
        self.downloading.clear();
        self.download_refresh = Default::default();
        self.scanning = false;
        self.covers = Default::default();
        self.favorites.clear();
        self.lyrics = None;
        self.offline = false;
        self.probe = None;
        self.login = Login {
            profile: self.login.profile.clone(),
            ..Default::default()
        };
    }

    pub fn clear_pages(&mut self) {
        self.pending.clear();
        self.pages.clear();
        self.errors.clear();
    }
    pub fn invalidate(&mut self, key: &Query) {
        self.pending.remove(key);
        self.pages.pop(key);
        self.errors.remove(key);
    }
    pub fn listing(&mut self, key: Query) -> Option<Arc<Listing>> {
        if let Some(result) = self.pages.get(&key) {
            return Some(result.clone());
        }
        if !self.errors.contains_key(&key) {
            self.fetch(key, 0);
        }
        None
    }
    pub fn fetch(&mut self, key: Query, offset: usize) {
        let Some(c) = self.catalog.clone() else {
            return;
        };
        if self.pending.contains_key(&key) {
            return;
        }
        self.request_id += 1;
        let id = self.request_id;
        self.pending.insert(key.clone(), id);
        self.errors.remove(&key);
        let q = key.clone();
        let offline = self.offline;
        let a = if c.client.is_some()
            && !offline
            && !matches!(
                q,
                Query::History
                    | Query::Downloads
                    | Query::Episodes(..)
                    | Query::Taddy(_)
                    | Query::Podcasts
                    | Query::Stations
            ) {
            Account::default()
        } else {
            self.account.for_query(&q)
        };
        self.jobs.run(
            Group::Browse,
            move || {
                if offline && c.client.is_some() {
                    c.offline_listing(&q, &a)
                } else {
                    c.load(&q, &a, offset)
                }
            },
            move |app, result| {
                if app.pending.get(&key) != Some(&id) {
                    return;
                }
                app.pending.remove(&key);
                match result {
                    Ok(mut data) => {
                        if !offline && app.client().is_some() && offset == 0 {
                            app.cache_playlist_listing(&key, &data);
                        }
                        if key == Query::Favorites
                            && !offline
                            && app.client().is_some()
                            && app.account.offline.pending.is_empty()
                            && app.account.sync_favorites(&data.music)
                        {
                            app.favorites.clear();
                            app.invalidate(&Query::Downloads);
                            app.invalidate(&Query::Albums(backend::AlbumOrder::Starred));
                            app.persist();
                        }
                        if !data.streams.is_empty() {
                            app.account
                                .streams
                                .extend(std::mem::take(&mut data.streams));
                        }
                        if offset == 0 {
                            app.pages.put(key, Arc::new(data));
                        } else if let Some(old) = app.pages.get_mut(&key) {
                            Arc::make_mut(old).extend(data);
                        }
                    }
                    Err(e) => {
                        if e == backend::AUTH_ERROR {
                            app.probe = Some(Instant::now());
                        }
                        app.errors.insert(key, e);
                    }
                }
            },
        );
    }
    pub fn rescan(&mut self) {
        if self.scanning {
            return;
        }
        self.clear_pages();
        if let Some(c) = self.catalog.clone()
            && c.client.is_none()
        {
            self.scanning = true;
            self.jobs.run(
                Group::Browse,
                move || c.files.scan(),
                |app, result| {
                    app.scanning = false;
                    match result {
                        Ok(tracks) => {
                            app.catalog.as_mut().unwrap().tracks = Arc::new(tracks);
                            app.clear_pages();
                            app.covers = Default::default();
                        }
                        Err(e) => app.tell(e),
                    }
                },
            );
        }
        self.refresh_downloads();
        self.probe = Some(Instant::now());
    }
    fn tick(&mut self) {
        if self.login.waiting_for_access {
            self.sign_in();
        }
        while let Ok(update) = self.jobs.rx.try_recv() {
            update(self);
        }
        let now = Instant::now();
        if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.notice = None;
        }
        if self.probe.is_some_and(|due| now >= due)
            && let Some(c) = self.client().cloned()
        {
            self.probe = None;
            self.jobs.run(
                Group::Browse,
                move || c.ping(),
                |app, result| {
                    if result.as_ref().err().map(String::as_str) == Some(backend::AUTH_ERROR) {
                        app.logout();
                        app.login.error = backend::AUTH_ERROR.into();
                        return;
                    }
                    let down = result.is_err();
                    if app.offline != down {
                        app.clear_pages();
                        app.covers = Default::default();
                    }
                    if down && app.should_sign_out() {
                        app.logout();
                        return;
                    }
                    app.offline = down;
                    app.probe =
                        Some(Instant::now() + Duration::from_secs(if down { 8 } else { 30 }));
                },
            );
        }
        if self.nav.search_due.is_some_and(|due| now >= due) {
            self.nav.search_due = None;
            self.nav.query = self.nav.search.trim().to_owned();
        }
        self.poll_player();
        self.offline_tick();
        self.player_tick();
        self.update_tick();
        #[cfg(target_os = "android")]
        self.poll_import();
        if audio::back_pressed() || self.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if egui::Popup::is_any_open(&self.ctx) {
                egui::Popup::close_all(&self.ctx);
            } else if self.login.busy {
                self.jobs.reset();
                self.login.busy = false;
                self.login.waiting_for_access = false;
            } else if !self.nav.back() {
                audio::exit();
            }
        }
    }
}

impl eframe::App for Rustio {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        audio::input(ctx, raw);
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.tick();
        self.draw(ctx);
        if self.prefs.appearance.haptics
            && ctx.input(|i| i.pointer.primary_clicked())
            && ctx.is_pointer_over_area()
        {
            crate::platform::tap();
        }
        ctx.request_repaint_after(Duration::from_millis(if self.status.playing {
            100
        } else {
            500
        }));
    }
}

#[cfg(test)]
mod tests;
