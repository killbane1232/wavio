use super::*;
use crate::{backend::AlbumOrder, storage::LocalPlaylist};
use egui::{Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, vec2};
use std::thread;

fn song(i: usize) -> Track {
    Track {
        id: format!("song-{i}"),
        title: format!("Трек {i}"),
        artist: "Artist".into(),
        album: "Альбом".into(),
        album_id: "m".into(),
        artist_id: "a".into(),
        track: i as u32,
        genre: "Rock".into(),
        duration: 150,
        suffix: "flac".into(),
        ..Default::default()
    }
}

fn client(root: &std::path::Path) -> Rustio {
    let mut app = Rustio::new(Context::default(), root.into(), "ru_RU.UTF-8");
    app.login.profile.source = Source::Local;
    app.enter(
        None,
        Library::local(root, root),
        (1..=12).map(song).collect(),
    );
    app.account.queue.play(vec![song(1), song(2)], 0);
    app.account.playlists.push(LocalPlaylist {
        id: "1".into(),
        name: "Playlist".into(),
        tracks: vec![song(1), song(1)],
    });
    app.account.history.push(song(1));
    app.prefs.radio = false;
    app
}

fn frame(app: &mut Rustio, size: Vec2, events: Vec<Event>) -> FullOutput {
    app.tick();
    let ctx = app.ctx.clone();
    ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ctx| app.draw(ctx),
    )
}
fn settle(app: &mut Rustio, size: Vec2) -> FullOutput {
    let start = Instant::now();
    loop {
        let output = frame(app, size, vec![]);
        if app.pending.is_empty() {
            return output;
        }
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "did not load: {:?}",
            app.pending
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn press(app: &mut Rustio, label: &str) {
    let size = vec2(446., 912.);
    let output = settle(app, size);
    let pos = output
        .shapes
        .iter()
        .rev()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() / 2.),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Missing: {label}"));
    assert!(
        Rect::from_min_size(Pos2::ZERO, size).contains(pos),
        "{label} is offscreen at {pos:?}"
    );
    let events = [true, false].map(|pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    frame(app, size, events.into());
}

#[test]
fn tabs_retain_independent_stacks_and_mini_player_returns_to_origin() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    press(&mut app, "Моя медиатека");
    assert_eq!(app.nav.page(), &Page::Library);
    press(&mut app, "Все треки");
    assert!(matches!(app.nav.page(), Page::List(Query::Tracks, ..)));
    press(&mut app, "Поиск");
    assert_eq!(app.nav.page(), &Page::Search);
    press(&mut app, "Rock");
    assert!(matches!(app.nav.page(), Page::List(Query::Genre(_), ..)));
    press(&mut app, "Моя медиатека");
    assert!(matches!(app.nav.page(), Page::List(Query::Tracks, ..)));
    press(&mut app, "Трек 1");
    assert_eq!(app.nav.page(), &Page::Player);
    app.nav.back();
    assert!(matches!(app.nav.page(), Page::List(Query::Tracks, ..)));
}

#[test]
fn primary_screens_render_with_local_data_at_phone_and_tablet_widths() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    let pages = [
        Page::Home,
        Page::Library,
        Page::Search,
        Page::Settings,
        Page::Servers,
        Page::Language,
        Page::Podcasts,
        Page::Radio,
        Page::Queue,
        Page::Player,
        Page::Lyrics,
        Page::List(Query::Album("m".into()), "Альбом".into(), None),
        Page::List(Query::Albums(AlbumOrder::Newest), "Новые".into(), None),
        Page::List(Query::Artist("a".into()), "Artist".into(), None),
        Page::List(Query::Tracks, "Все треки".into(), None),
        Page::List(Query::Downloads, "Downloads".into(), None),
    ];
    for size in [vec2(320., 600.), vec2(446., 912.), vec2(840., 410.)] {
        for page in &pages {
            app.nav.stacks[0] = vec![page.clone()];
            app.lyrics = Some((
                "song-1".into(),
                Some("[00:00.0]First\n[00:03.0]Second".into()),
            ));
            let output = settle(&mut app, size);
            let shapes = app.ctx.tessellate(output.shapes, output.pixels_per_point);
            assert!(!shapes.is_empty(), "{page:?}");
            assert!(shapes.iter().all(|s| s.clip_rect.is_finite()));
        }
    }
}

#[test]
fn offline_catalog_uses_only_downloads_and_preserves_play_history_order() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    app.account.history = vec![song(2), song(4), song(1)];
    let c = app.catalog.as_mut().unwrap();
    c.downloads = Arc::new(vec![song(1), song(2)]);
    let list = c.offline_listing(&Query::History, &app.account).unwrap();
    assert_eq!(list.music.tracks, vec![song(2), song(1)]);
    let query = Query::Search("трек".into());
    let list = c.offline_listing(&query, &app.account).unwrap();
    assert_eq!(list.music.tracks, vec![song(1), song(2)]);
    let query = Query::Albums(AlbumOrder::Alphabetical);
    assert_eq!(
        c.offline_listing(&query, &app.account)
            .unwrap()
            .music
            .albums[0]
            .count,
        2
    );
}

#[test]
fn signing_out_discards_queued_results_and_restored_session() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    let session = root.path().join("session.json");
    storage::write(&session, &Session::Local(root.path().to_owned())).unwrap();
    let (release, gate) = std::sync::mpsc::channel();
    let (started, waiting) = std::sync::mpsc::channel();
    app.jobs.run(
        Group::Browse,
        move || {
            started.send(()).unwrap();
            gate.recv().unwrap();
        },
        |app, _| app.account.history.push(song(99)),
    );
    waiting.recv_timeout(Duration::from_secs(3)).unwrap();
    app.logout();
    release.send(()).unwrap();
    let now = Instant::now();
    while now.elapsed() < Duration::from_millis(100) {
        if let Ok(update) = app.jobs.rx.recv_timeout(Duration::from_millis(10)) {
            update(&mut app);
        }
    }
    assert!(app.account.history.is_empty());
    assert!(app.account.queue.current().is_none());
    assert!(!session.exists());
    assert!(app.catalog.is_none());
}

#[test]
fn search_shows_localized_genre_totals_and_toggles_count_order() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    let size = vec2(446., 912.);
    let mut blues = song(13);
    blues.genre = "Blues".into();
    let tracks = Arc::make_mut(&mut app.catalog.as_mut().unwrap().tracks);
    tracks.extend([blues.clone(), blues]);
    app.nav.tab(1);
    let labels = |app: &mut Rustio| {
        settle(app, size)
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let text = labels(&mut app);
    assert!(text.iter().any(|s| s == "2 трека • 1 альбом"));
    assert!(text.iter().any(|s| s == "12 треков • 1 альбом"));
    for (current, first) in [("По алфавиту", "Blues"), ("По количеству треков", "Rock")]
    {
        press(&mut app, current);
        settle(&mut app, size);
        press(&mut app, "По количеству треков");
        assert!(!egui::Popup::is_any_open(&app.ctx));
        let text = labels(&mut app);
        let first_tile = text.iter().find(|s| matches!(s.as_str(), "Blues" | "Rock"));
        assert_eq!(first_tile.map(String::as_str), Some(first));
    }
}

#[test]
fn offline_favorites_keep_the_latest_known_state_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    let catalog = app.catalog.as_mut().unwrap();
    let mut previous = song(1);
    previous.starred = true;
    catalog.downloads = Arc::new(vec![previous, song(2)]);
    let favorites = |account: &Account| {
        catalog
            .offline_listing(&Query::Favorites, &account.for_query(&Query::Favorites))
            .unwrap()
            .music
    };
    assert_eq!(favorites(&app.account).tracks[0].id, "song-1");
    app.account
        .set_starred(ItemKind::Track, "song-1".into(), false, true);
    let path = storage::account_path(root.path(), "session");
    storage::write(&path, &app.account).unwrap();
    let mut account: Account = storage::read(&path).unwrap();
    assert!(favorites(&account).tracks.is_empty());

    let saved = backend::Library {
        tracks: vec![song(2), song(3)],
        albums: vec![backend::Album {
            id: "m".into(),
            ..Default::default()
        }],
        artists: vec![backend::Artist {
            id: "a".into(),
            ..Default::default()
        }],
    };
    assert!(account.sync_favorites(&saved));
    assert!(!account.sync_favorites(&saved));
    storage::write(&path, &account).unwrap();
    let mut account: Account = storage::read(&path).unwrap();
    let available = favorites(&account);
    assert_eq!(available.tracks.len(), 1);
    assert_eq!(available.tracks[0].id, "song-2");
    assert!(available.tracks[0].starred);
    assert_eq!(available.albums[0].id, "m");
    assert_eq!(available.artists[0].id, "a");
    let downloads = catalog
        .offline_listing(&Query::Downloads, &account)
        .unwrap();
    assert!(!downloads.music.tracks[0].starred);
    assert!(downloads.music.tracks[1].starred);
    assert!(account.sync_favorites(&backend::Library::default()));
    assert!(favorites(&account).tracks.is_empty());
}

#[test]
fn offline_server_favorites_are_queued_and_local_favorites_are_immediate() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    app.offline = true;
    let starred = Query::Albums(AlbumOrder::Starred);
    app.pages.put(Query::Favorites, Arc::default());
    app.pages.put(starred.clone(), Arc::default());
    app.star(ItemKind::Album, "m".into(), false);
    assert!(app.account.starred(ItemKind::Album, "m"));
    assert!(!app.pages.contains(&starred));
    assert!(!app.pages.contains(&Query::Favorites));
    app.star(ItemKind::Track, "song-1".into(), false);
    assert!(app.account.queue.current().unwrap().starred);

    let server = serde_json::from_value(serde_json::json!({
        "base":"https://server.example",
        "kind":"navidrome",
        "username":"test",
        "credentials":{"ApiKey":"fixture"}
    }))
    .unwrap();
    app.catalog.as_mut().unwrap().client = Some(server);
    app.star(ItemKind::Track, "song-1".into(), true);
    assert_eq!(
        app.notice.as_ref().unwrap().0,
        app.t("pendingChanges.autoSyncHint")
    );
    assert!(!app.starred(ItemKind::Track, "song-1", false));
    assert!(!app.account.queue.current().unwrap().starred);
    assert_eq!(app.account.offline.pending.len(), 1);
}

#[test]
fn grid_and_scoped_search_open_playlists_in_the_library_stack() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = client(dir.path());
    app.nav.tab(2);
    app.nav.grid = true;
    press(&mut app, "Playlist");
    assert!(matches!(app.nav.page(),Page::List(Query::Playlist(id), ..) if id=="1"));
    assert!(app.nav.back());
    app.nav.push(Page::LibrarySearch);
    app.nav.filter = "playLI".into();
    press(&mut app, "Playlist");
    assert!(matches!(app.nav.page(),Page::List(Query::Playlist(id), ..) if id=="1"));
    assert_eq!(app.nav.tab, 2);
    assert_eq!(app.nav.stacks[1], [Page::Search]);
}

#[test]
fn reopening_same_account_restores_last_write_and_only_referenced_feeds() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = client(dir.path());
    app.account
        .streams
        .insert("song-1".into(), "https://example.test/1".into());
    app.account
        .streams
        .insert("song-42".into(), "https://example.test/42".into());
    app.persist();
    app.account.queue.cycle_repeat();
    app.persist();
    app.logout();
    app.enter(None, Library::local(dir.path(), dir.path()), vec![]);
    assert_eq!(app.account.queue.repeat, crate::queue::Repeat::All);
    assert_eq!(app.account.streams.len(), 1);
    assert!(app.account.streams.contains_key("song-1"));
}

#[test]
fn a_track_menu_targets_the_tapped_occurrence_in_an_album() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = client(dir.path());
    let size = vec2(446., 912.);
    app.nav.list(Query::Album("m".into()), "Альбом", None);
    let output = settle(&mut app, size);
    let y = output
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "Трек 2" => {
                Some(t.pos.y + t.galley.size().y / 2. + 12.)
            }
            _ => None,
        })
        .expect("second track");
    let pos = egui::pos2(size.x - 36., y);
    let click = [true, false].map(|pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    frame(&mut app, size, click.into());
    assert!(matches!(app.nav.sheet,Some(Sheet::Track(ref t,None)) if t.id=="song-2"));
    assert_eq!(app.account.queue.current().unwrap().id, "song-1");
    assert!(app.nav.back());
    assert!(app.nav.sheet.is_none());
}

#[test]
fn rapid_selection_cancel_and_logout_discard_pending_sources() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = client(dir.path());
    let (release, gate) = std::sync::mpsc::channel();
    app.jobs
        .run(Group::Playback, move || gate.recv().unwrap(), |_, _| {});
    app.play_at(vec![song(1)], 0, None, 20.);
    assert!(app.starting());
    app.play(vec![song(2)], 0, None, None);
    app.seek(50.);
    app.sync_player(true);
    assert!(app.starting());
    app.toggle_play();
    assert!(!app.starting());
    // The marker is sent after all cancelled loads in this serial pool.
    app.jobs.run(
        Group::Playback,
        || (),
        |app, _| app.account.searches.push("finished".into()),
    );
    release.send(()).unwrap();
    while app.account.searches.is_empty() {
        let update = app.jobs.rx.recv_timeout(Duration::from_secs(3)).unwrap();
        update(&mut app);
    }
    assert!(app.notice.is_none());
    assert_eq!(app.account.queue.current().unwrap().id, "song-2");
    assert!(!app.loaded);
    app.toggle_play();
    assert!(app.starting());
    app.logout();
    assert!(!app.starting());
}

#[test]
fn album_metadata_is_shared_until_the_scan_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = client(dir.path());
    let c = app.catalog.as_mut().unwrap();
    let first = c.files.collections(&c.tracks);
    let next = c.files.collections(&c.tracks);
    assert!(Arc::ptr_eq(&first, &next));
    assert!(first.tracks.is_empty());
    assert_eq!(first.albums[0].count, 12);
    c.tracks = Arc::new(vec![song(5)]);
    let refreshed = c.files.collections(&c.tracks);
    assert!(!Arc::ptr_eq(&first, &refreshed));
    assert_eq!(refreshed.albums[0].count, 1);
}

#[test]
fn playback_settings_drive_mini_buttons_and_restore_without_playing() {
    use crate::player::{Button, Panel};
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    app.nav.push(Page::Settings);
    let menu = app.t("settings.menu.playback.title").to_owned();
    press(&mut app, &menu);
    assert_eq!(*app.nav.page(), Page::Preferences("playback"));
    let endless = app
        .t("settings.playbackSettings.endlessPlaybackLabel")
        .to_owned();
    press(&mut app, &endless);
    assert!(app.prefs.sound.endless);
    let lyrics = app
        .t("settings.displaySettings.lyricsSourceLabel")
        .to_owned();
    press(&mut app, &lyrics);
    assert!(matches!(
        app.nav.sheet,
        Some(Sheet::Playback(Panel::Lyrics))
    ));
    let off = app
        .t("settings.displaySettings.lyricsSourceOptions.off")
        .to_owned();
    press(&mut app, &off);
    assert_eq!(app.prefs.player.source, "off");
    app.nav.open(Sheet::Playback(Panel::Mini));
    // Allow the newly anchored sheet to measure its content before tapping.
    settle(&mut app, vec2(446., 912.));
    settle(&mut app, vec2(446., 912.));
    let repeat = app
        .t("settings.playbackSettings.floatingPlayerActions.repeat")
        .to_owned();
    press(&mut app, &repeat);
    assert_eq!(app.prefs.player.mini, [Button::Cast, Button::Repeat]);
    app.nav.back();
    // Hit the second configured mini-player slot.
    settle(&mut app, vec2(446., 912.));
    settle(&mut app, vec2(446., 912.));
    let pos = Pos2::new(364.5, 818.);
    let events = [true, false].map(|pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    frame(&mut app, vec2(446., 912.), events.into());
    assert_eq!(app.account.queue.repeat, crate::queue::Repeat::All);
    assert!(!app.starting() && !app.loaded);
    let prefs: Preferences = storage::read(&root.path().join("preferences.json")).unwrap();
    assert_eq!(prefs.player.mini, app.prefs.player.mini);
    assert_eq!(prefs.player.source, "off");
    assert!(prefs.sound.endless);
}

#[test]
fn compact_player_quality_can_share_the_row_with_ratings() {
    let root = tempfile::tempdir().unwrap();
    let mut app = client(root.path());
    let mut t = song(9);
    t.bitrate = 900;
    t.sample_rate = 44100;
    app.account.queue.play(vec![t], 0);
    app.prefs.player.rating = true;
    app.prefs.player.waveform = true;
    app.nav.push(Page::Player);
    let size = vec2(320., 600.);
    let output = settle(&mut app, size);
    assert!(
        output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("44.1 kHz")))
    );
    app.prefs.show_quality = false;
    let output = settle(&mut app, size);
    assert!(
        !output
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("44.1 kHz")))
    );
    let pos = Pos2::new(283.5, 373.1);
    let events = [true, false].map(|pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    frame(&mut app, size, events.into());
    assert_eq!(app.account.ratings.get("song-9"), Some(&5));
}
