use super::*;
use reqwest::blocking::{Request, RequestBuilder};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use url::Url;

#[derive(Default)]
struct Fixture {
    responses: VecDeque<Value>,
    requests: Vec<Request>,
}

thread_local! {
    static HTTP: RefCell<Option<Fixture>> = const { RefCell::new(None) };
}

fn fixture(responses: impl IntoIterator<Item = Value>) {
    HTTP.replace(Some(Fixture {
        responses: responses.into_iter().collect(),
        requests: Vec::new(),
    }));
}

pub(super) fn active() -> bool {
    HTTP.with_borrow(Option::is_some)
}

pub(super) fn request(req: RequestBuilder) -> Result<Value> {
    HTTP.with_borrow_mut(|mock| {
        let mock = mock.as_mut().unwrap();
        mock.requests.push(req.build().unwrap());
        Ok(mock.responses.pop_front().expect("unexpected request"))
    })
}

fn requests() -> Vec<Request> {
    let mock = HTTP.take().unwrap();
    assert!(mock.responses.is_empty());
    mock.requests
}

fn ok(mut data: Value) -> Value {
    data["status"] = json!("ok");
    json!({"subsonic-response": data})
}

fn failure(code: i64) -> Value {
    json!({"subsonic-response":{"status":"failed","error":{"code":code,"message":"sensitive"}}})
}

fn query(url: &Url) -> BTreeMap<String, String> {
    url.query_pairs().into_owned().collect()
}

fn jelly() -> Client {
    Client::login(
        ServerType::Jellyfin,
        "https://server.example/sub/",
        "me",
        "password",
    )
    .unwrap()
}

fn server() -> Client {
    Client::login(
        ServerType::Navidrome,
        "https://server.example/sub/",
        "me",
        "password",
    )
    .unwrap()
}

fn jelly_auth() -> Value {
    json!({"User":{"Id":"user"},"AccessToken":"token"})
}

#[test]
fn normalizes_server_paths_and_encodes_credentials_and_ids() {
    fixture([ok(json!({})), ok(json!({})), ok(json!({}))]);
    let first = server();
    let next = server();
    let other = Client::login(
        ServerType::OpenSubsonic,
        "server.example/sub",
        "user",
        "password",
    )
    .unwrap();
    assert_eq!(first.scope(), next.scope());
    assert_ne!(first.scope(), other.scope());
    let saved = serde_json::to_string(&first).unwrap();
    assert!(!saved.contains("password"));
    let restored: Client = serde_json::from_str(&saved).unwrap();
    let stream = Url::parse(&restored.stream("song?a=b/c&+").url).unwrap();
    assert_eq!(stream.path(), "/sub/rest/stream");
    let params = query(&stream);
    assert_eq!(params["format"], "raw");
    assert_eq!(params["id"], "song?a=b/c&+");
    assert_eq!(
        params["t"],
        format!("{:x}", md5::compute(format!("password{}", params["s"])))
    );
    assert!(!params.contains_key("p"));
    let sent = requests();
    assert_eq!(sent[0].url().path(), "/sub/rest/ping");
    assert_ne!(query(sent[0].url())["s"], query(sent[1].url())["s"]);
}

#[test]
fn login_validates_url_and_ignores_server_error_text() {
    fixture([failure(40), failure(50), json!({"unrelated":"html"})]);
    for url in [
        "",
        "ftp://host",
        "https://a:b@host",
        "https://host?q=token",
        "https://host#fragment",
    ] {
        assert!(Client::login(ServerType::Navidrome, url, "me", "password").is_err());
    }
    for error in [AUTH_ERROR, "Subsonic 50", "Invalid server response"] {
        let result = Client::login(ServerType::OpenSubsonic, "https://host", "me", "pass");
        assert_eq!(result.err().as_deref(), Some(error));
    }
    assert_eq!(requests().len(), 3);
}

#[test]
fn legacy_password_fallback_is_exclusive_and_never_saved() {
    fixture([failure(41), ok(json!({}))]);
    let client = Client::login(ServerType::OpenSubsonic, "https://host", "me", "Æ").unwrap();
    let sent = requests();
    let params = query(sent[1].url());
    assert_eq!(params["p"], "enc:c386");
    assert!(!params.contains_key("s") && !params.contains_key("t"));
    let serialized = serde_json::to_string(&client).unwrap();
    assert!(!serialized.contains("c386"));
    let restored: Client = serde_json::from_str(&serialized).unwrap();
    assert_eq!(restored.ping().unwrap_err(), AUTH_ERROR);
}

#[test]
fn api_key_authentication_never_mixes_credentials() {
    fixture([
        ok(json!({"openSubsonicExtensions":[{"name":"apiKeyAuthentication"}]})),
        ok(json!({})),
        ok(json!({"tokenInfo":{"username":"me"}})),
    ]);
    let client = Client::login_api_key(ServerType::Navidrome, "https://host", "secret").unwrap();
    assert_eq!(client.username(), "me");
    let sent = requests();
    assert!(!query(sent[0].url()).contains_key("apiKey"));
    for params in [
        query(sent[1].url()),
        query(sent[2].url()),
        query(&Url::parse(&client.download_url("1")).unwrap()),
    ] {
        assert_eq!(params["apiKey"], "secret");
        for name in ["u", "s", "t", "p"] {
            assert!(!params.contains_key(name));
        }
    }
}

#[test]
fn subsonic_browse_handles_nested_wire_fields_ids_and_genres() {
    fixture([
        ok(json!({})),
        ok(
            json!({"artists":{"index":[{"artist":[{"id":"a","name":"A","albumCount":2}]},{"artist":[{"id":2,"name":"B"}]}]}}),
        ),
        ok(
            json!({"randomSongs":{"song":[{"id":"s","title":"S","bitRate":128,"duration":2.5,"starred":"2026-01-01","artists":[{"name":"A","id":"a"}]}]}}),
        ),
        ok(json!({"songsByGenre":{"song":[{"id":"t","genre":"R&B"}]}})),
        ok(json!({"searchResult3":{"song":[{"id":"e","genre":"Rock"}]}})),
        ok(json!({"albumList2":{"album":[{"id":"al","name":"Title"}]}})),
    ]);
    let client = server();
    let artists = client.artists().unwrap();
    assert_eq!(artists[0].count, 2);
    assert_eq!(artists[1].id, "2");
    let songs = client.random_songs(2).unwrap();
    assert_eq!(songs[0].artist_id, "a");
    assert_eq!(songs[0].duration, 3);
    assert!(songs[0].starred);
    assert_eq!(client.genre("R&B", 20, 10).unwrap()[0].id, "t");
    assert_eq!(client.songs(100, 50).unwrap()[0].id, "e");
    assert_eq!(
        client.albums(AlbumOrder::Newest, 0, 20).unwrap()[0].title,
        "Title"
    );
    let sent = requests();
    assert_eq!(query(sent[3].url())["genre"], "R&B");
    assert_eq!(query(sent[4].url())["query"], "");
    assert_eq!(query(sent[4].url())["songOffset"], "100");
    assert_eq!(query(sent[5].url())["type"], "newest");
}

#[test]
fn subsonic_bookmarks_use_milliseconds_and_only_send_server_ids() {
    fixture([
        ok(json!({})),
        ok(json!({"bookmarks":{"bookmark":[{"entry":{"id":"a&b","title":"A"},"position":12250}]}})),
        ok(json!({})),
        ok(json!({})),
        jelly_auth(),
    ]);
    let client = server();
    let mark = client.bookmarks().unwrap().remove(0);
    assert!(mark.remote);
    assert_eq!(mark.seconds(), 12.25);
    client.create_bookmark(&mark).unwrap();
    client.delete_bookmark("a&b").unwrap();
    assert!(client.delete_bookmark("rss:123").is_err());
    assert!(client.delete_bookmark("https://example.com/song").is_err());
    let other = jelly();
    assert!(!other.supports_bookmarks());
    assert!(other.create_bookmark(&mark).is_err());
    let sent = requests();
    assert_eq!(sent[1].url().path(), "/sub/rest/getBookmarks");
    assert_eq!(sent[2].url().path(), "/sub/rest/createBookmark");
    assert_eq!(sent[2].method(), Method::POST);
    assert_eq!(query(sent[2].url())["id"], "a&b");
    assert_eq!(query(sent[2].url())["position"], "12250");
    assert_eq!(sent[3].method(), Method::GET);
    assert_eq!(sent[3].url().path(), "/sub/rest/deleteBookmark");
}

#[test]
fn genre_counts_preserve_missing_values_and_prefer_explicit_song_totals() {
    fixture([
        ok(json!({})),
        ok(json!({"genres":{"genre":[{"value":"Folk", "songCount":"12", "albumCount":2}]}})),
        jelly_auth(),
        json!({"Items":[
            {"Name":"Folk","RecursiveItemCount":14,"SongCount":12,"AlbumCount":2},
            {"Name":"Rock","RecursiveItemCount":9},
            {"Name":"Blues"},
            {"Name":" "}
        ]}),
    ]);
    let sub = server().genres().unwrap();
    let genres = jelly().genres().unwrap();
    assert_eq!(genres.len(), 3);
    assert_eq!(sub[0], genres[0]);
    assert_eq!((genres[0].songs, genres[0].albums), (Some(12), Some(2)));
    assert_eq!((genres[1].songs, genres[1].albums), (Some(9), None));
    assert_eq!((genres[2].songs, genres[2].albums), (None, None));
    let sent = requests();
    assert_eq!(sent[1].url().path(), "/sub/rest/getGenres");
    assert_eq!(sent[3].url().path(), "/sub/MusicGenres");
    assert!(query(sent[3].url())["Fields"].contains("RecursiveItemCount"));
}

#[test]
fn track_pages_preserve_subsonic_queries_and_apply_jellyfin_order_on_server() {
    fixture([
        ok(json!({})),
        ok(json!({"searchResult3":{"song":[{"id":"s"}]}})),
        jelly_auth(),
        json!({"Items":[{"Id":"first"}]}),
        json!({"Items":[]}),
    ]);
    assert_eq!(
        server().track_page("A&B", "yearDesc", 200, 200).unwrap()[0].id,
        "s"
    );
    let jelly = jelly();
    assert_eq!(
        jelly.track_page("", "artistDesc", 500, 500).unwrap()[0].id,
        "first"
    );
    assert!(
        jelly
            .track_page("", "defaultAsc", 0, 1000)
            .unwrap()
            .is_empty()
    );
    let sent = requests();
    let sub = query(sent[1].url());
    assert_eq!(sub["query"], "A&B");
    assert_eq!(sub["songOffset"], "200");
    assert_eq!(sub["songCount"], "200");
    assert_eq!(sub["artistCount"], "0");
    assert_eq!(sub["albumCount"], "0");
    let browse = query(sent[3].url());
    assert_eq!(
        browse["SortBy"],
        "Artist,Album,ParentIndexNumber,IndexNumber"
    );
    assert_eq!(browse["SortOrder"], "Descending");
    assert_eq!(browse["Limit"], "500");
    assert_eq!(browse["StartIndex"], "500");
    assert_eq!(query(sent[4].url())["SortBy"], "SortName");
}

#[test]
fn jellyfin_track_search_combines_matches_before_paginating() {
    fixture([
        jelly_auth(),
        json!({"Items":[{"Id":"c","Name":"C"}]}),
        json!({"Items":[{"Id":"ar"}]}),
        json!({"Items":[{"Id":"al"}]}),
        json!({"Items":[{"Id":"a","Name":"A"},{"Id":"c","Name":"C"}]}),
        json!({"Items":[{"Id":"b","Name":"B"},{"Id":"a","Name":"A"}]}),
    ]);
    let page = jelly().track_page("Album", "artistDesc", 1, 2).unwrap();
    assert_eq!(
        page.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["b", "c"]
    );
    let sent = requests();
    assert_eq!(query(sent[1].url())["SearchTerm"], "Album");
    assert_eq!(sent[2].url().path(), "/sub/Artists");
    assert_eq!(query(sent[3].url())["IncludeItemTypes"], "MusicAlbum");
    assert_eq!(query(sent[4].url())["ArtistIds"], "ar");
    assert_eq!(query(sent[5].url())["AlbumIds"], "al");
}

#[test]
fn subsonic_playlist_chunking_preserves_order_and_duplicates() {
    fixture([
        ok(json!({})),
        ok(json!({"playlist":{"id":"created"}})),
        ok(json!({})),
        ok(json!({})),
    ]);
    let ids: Vec<_> = (0..235).map(|id| (id % 17).to_string()).collect();
    server().create_playlist("A & B", &ids).unwrap();
    let sent = requests();
    let mut actual = Vec::new();
    for req in &sent[1..] {
        let entries: Vec<_> = req
            .url()
            .query_pairs()
            .filter_map(|(name, value)| {
                matches!(name.as_ref(), "songId" | "songIdToAdd").then(|| value.into_owned())
            })
            .collect();
        assert!(entries.len() <= 100);
        actual.extend(entries);
    }
    assert_eq!(actual, ids);
    assert_eq!(query(sent[3].url())["playlistId"], "created");
}

#[test]
fn authenticated_jellyfin_maps_tracks_and_never_saves_password() {
    fixture([
        jelly_auth(),
        json!({"Items":[{"Id":"track","Name":"Title","Artists":["A","B"],"AlbumId":"album","RunTimeTicks":15000000,
            "ArtistItems":[{"Id":"1"}],"UserData":{"IsFavorite":true},"MediaSources":[{"Container":"mov,mp4","MediaStreams":[{"Type":"Audio","BitRate":99990}]}]}]}),
        Value::Null,
        Value::Null,
    ]);
    let client = jelly();
    let serialized = serde_json::to_string(&client).unwrap();
    assert!(!serialized.contains("password"));
    let client: Client = serde_json::from_str(&serialized).unwrap();
    let tracks = client.album("album").unwrap();
    let t = &tracks[0];
    assert!(t.starred);
    assert_eq!(t.duration, 2);
    assert_eq!(t.bitrate, 100);
    assert_eq!(t.artist, "A, B");
    assert_eq!(t.cover.as_deref(), Some("album"));
    assert_eq!(t.suffix, "mov");
    client.star(ItemKind::Track, "item/sub", false).unwrap();
    client.scrobble_at("track", true, 12).unwrap();
    let sent = requests();
    assert_eq!(sent[0].method(), Method::POST);
    assert_eq!(sent[0].url().path(), "/sub/Users/AuthenticateByName");
    assert!(
        !sent[0].headers()["authorization"]
            .to_str()
            .unwrap()
            .contains("Token=")
    );
    assert!(
        sent[1].headers()["authorization"]
            .to_str()
            .unwrap()
            .contains("Token=\"token\"")
    );
    assert_eq!(sent[2].method(), Method::DELETE);
    assert_eq!(
        sent[2].url().path(),
        "/sub/Users/user/FavoriteItems/item%2Fsub"
    );
    let body: Value = serde_json::from_slice(sent[3].body().unwrap().as_bytes().unwrap()).unwrap();
    assert_eq!(body["PositionTicks"], 120_000_000);
}

#[test]
fn jellyfin_album_ranking_sums_plays_and_restores_order() {
    fixture([
        jelly_auth(),
        json!({"Items":[
            {"Id":"1","AlbumId":"a","UserData":{"PlayCount":2,"LastPlayedDate":"2024"}},
            {"Id":"2","AlbumId":"b","UserData":{"PlayCount":3,"LastPlayedDate":"2023"}},
            {"Id":"3","AlbumId":"a","UserData":{"PlayCount":2,"LastPlayedDate":"2022"}},
        ]}),
        json!({"Items":[{"Id":"b"},{"Id":"a"}]}),
    ]);
    let albums = jelly().albums(AlbumOrder::Frequent, 0, 10).unwrap();
    assert_eq!(albums[0].id, "a");
    assert_eq!(albums[1].id, "b");
    let sent = requests();
    assert_eq!(query(sent[1].url())["IncludeItemTypes"], "Audio");
    assert_eq!(query(sent[2].url())["Ids"], "a,b");
}

#[test]
fn stream_profiles_translate_transcoding_caps_and_seek_offsets() {
    fixture([ok(json!({})), jelly_auth()]);
    let sub = server().stream_with("item", "raw", Some(160), 42);
    let params = query(&Url::parse(&sub.url).unwrap());
    assert!(!params.contains_key("format"));
    assert_eq!(params["maxBitRate"], "160");
    assert_eq!(params["timeOffset"], "42");
    let client = jelly();
    let stream = client.stream_with("item", "opus", Some(160), 42);
    let params = query(&Url::parse(&stream.url).unwrap());
    assert_eq!(params["TranscodingContainer"], "ogg");
    assert_eq!(params["StartTimeTicks"], "420000000");
    assert_eq!(params["AudioBitRate"], "160000");
    assert_eq!(params["MaxStreamingBitrate"], "160000");
    assert_eq!(
        query(&Url::parse(&client.cover_url("album", 256)).unwrap())["ApiKey"],
        "token"
    );
    requests();
}

#[test]
fn third_party_media_validates_schemes_and_isolates_credentials() {
    fixture([
        json!({"data":{"results":{"podcastSeries":[{"uuid":"s","name":"Show","authorName":"Editor"}]}}}),
        json!({"data":{"getPodcastSeries":{"name":"Show","episodes":[
            {"uuid":"1","audioUrl":"file:///local/private"},
            {"uuid":"2","audioUrl":"https://media.example/episode","duration":25}
        ]}}}),
    ]);
    let shows = taddy_search("user", "key", "show request").unwrap();
    let episodes = taddy_episodes("user", "key", &shows[0].id).unwrap();
    assert_eq!(episodes.len(), 1);
    assert_eq!(episodes[0].track.id, "taddy:2");
    assert_eq!(
        episodes[0].url.as_deref(),
        Some("https://media.example/episode")
    );
    assert!(mapping::station(&json!({"id":"x","streamUrl":"file:///private"})).is_none());
    for req in requests() {
        assert_eq!(req.url().host_str(), Some("api.taddy.org"));
        assert_eq!(req.headers()["x-api-key"], "key");
        assert!(!req.headers().contains_key("authorization"));
    }
}

#[test]
fn lyric_timestamps_use_milliseconds_and_signed_offsets() {
    fixture([
        ok(json!({})),
        ok(
            json!({"lyricsList":{"structuredLyrics":[{"offset":100,"line":[{"value":"line","start":61405}]}]}}),
        ),
        jelly_auth(),
        json!({"Lyrics":[{"Text":"1","Start":123450000},{"Text":"untimed"}]}),
    ]);
    let track = Track {
        id: "id".into(),
        ..Default::default()
    };
    assert_eq!(server().lyrics(&track).unwrap(), "[01:01.305]line");
    assert_eq!(jelly().lyrics(&track).unwrap(), "[00:12.345]1\nuntimed");
    requests();
}

#[test]
fn similar_tracks_use_sonic_matches_then_fall_back_to_standard_results() {
    fixture([
        ok(json!({})),
        ok(json!({"openSubsonicExtensions":[{"name":"sonicSimilarity"}]})),
        ok(json!({"sonicMatch":[{"entry":{"id":"a","userRating":4}},{"entry":{"id":"a"}}]})),
        ok(json!({"sonicMatch":[]})),
        ok(json!({"similarSongs2":{"song":[{"id":"seed"},{"id":"b"}]}})),
    ]);
    let server = server();
    let first = server.similar("seed").unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].rating, 4);
    let fallback = server.similar("seed").unwrap();
    assert_eq!(fallback[0].id, "b");
    let sent = requests();
    assert_eq!(sent[2].url().path(), "/sub/rest/getSonicSimilarTracks");
    assert_eq!(sent[4].url().path(), "/sub/rest/getSimilarSongs2");
}

#[test]
fn jellyfin_hydrates_audio_matches_in_rank_order() {
    fixture([
        jelly_auth(),
        json!({}),
        json!([{"item_id":"b"},{"item_id":"a"}]),
        json!({"Items":[{"Id":"a"},{"Id":"b","UserData":{"Rating":5}}]}),
    ]);
    let matches = jelly().similar("seed").unwrap();
    assert_eq!(matches[0].id, "b");
    assert_eq!(matches[0].rating, 5);
    assert_eq!(query(requests()[3].url())["Ids"], "b,a");
}

#[test]
fn ratings_validate_range_and_map_to_server_semantics() {
    fixture([
        ok(json!({})),
        ok(json!({})),
        jelly_auth(),
        Value::Null,
        Value::Null,
    ]);
    let c = server();
    assert!(c.rate("song", 6).is_err());
    c.rate("song", 0).unwrap();
    let j = jelly();
    j.rate("song", 2).unwrap();
    j.rate("song", 3).unwrap();
    let sent = requests();
    assert_eq!(sent[1].url().path(), "/sub/rest/setRating");
    assert_eq!(query(sent[1].url())["rating"], "0");
    assert_eq!(sent[3].url().path(), "/sub/Users/user/Items/song/Rating");
    assert_eq!(query(sent[3].url())["Likes"], "false");
    assert_eq!(query(sent[4].url())["Likes"], "true");
}

#[test]
fn removing_duplicate_playlist_entries_uses_original_occurrence_and_rejects_stale_indices() {
    let song = Track {
        id: "song".into(),
        ..Default::default()
    };
    fixture([
        ok(json!({})),
        ok(json!({"playlist":{"entry":[{"id":"song"},{"id":"song"}]}})),
        ok(json!({})),
        ok(json!({"playlist":{"entry":[{"id":"other"}]}})),
        jelly_auth(),
        json!({"Items":[{"Id":"song","PlaylistItemId":"one"},{"Id":"song","PlaylistItemId":"two"}]}),
        Value::Null,
        json!({"Items":[{"Id":"song"},{"Id":"song"}]}),
    ]);
    let c = server();
    c.remove_from_playlist("p", 1, &song).unwrap();
    assert!(c.remove_from_playlist("p", 0, &song).is_err());
    let j = jelly();
    j.remove_from_playlist("p", 1, &song).unwrap();
    assert!(j.remove_from_playlist("p", 1, &song).is_err());
    let sent = requests();
    assert_eq!(query(sent[2].url())["songIndexToRemove"], "1");
    assert_eq!(sent[6].method(), Method::DELETE);
    assert_eq!(sent[6].url().path(), "/sub/Playlists/p/Items");
    assert_eq!(query(sent[6].url())["EntryIds"], "two");
}

#[test]
fn play_queue_restores_timestamp_numeric_ids_and_repeated_post_fields() {
    fixture([
        ok(json!({})),
        ok(
            json!({"playQueue":{"current":1, "position": 5007, "changed":"2025-01-01T00:00:00.435321000Z", "entry":[{"id":"1"},{"id":"a&b"},{"id":1}]}}),
        ),
        ok(json!({})),
        ok(json!({"playQueue":{"current":1, "entry":[{"id":"a"},{"id":"b"}]}})),
    ]);
    let client = server();
    let queue = client.play_queue().unwrap().unwrap();
    assert_eq!(queue.index, 0);
    assert_eq!(queue.changed_ms, Some(1_735_689_600_435));
    assert_eq!(queue.position_ms, 5007);
    let ids: Vec<_> = queue.tracks.into_iter().map(|t| t.id).collect();
    client.save_queue(&ids, "1", queue.position_ms).unwrap();
    assert_eq!(client.play_queue().unwrap().unwrap().index, 1);
    let reqs = requests();
    assert_eq!(reqs[2].method(), Method::POST);
    assert!(!query(reqs[2].url()).contains_key("id"));
    assert_eq!(
        reqs[2].body().unwrap().as_bytes().unwrap(),
        b"id=1&id=a%26b&id=1&current=1&position=5007"
    );
}

#[test]
fn downloads_keep_original_files_or_use_the_selected_container() {
    fixture([ok(json!({})), jelly_auth()]);
    let client = server();
    let original = client.download_as("id", "raw", 0);
    assert!(
        Url::parse(&original.url)
            .unwrap()
            .path()
            .ends_with("/download")
    );
    let mp3 = client.download_as("id", "mp3", 192);
    let params = query(&Url::parse(&mp3.url).unwrap());
    assert_eq!(params["format"], "mp3");
    assert_eq!(params["maxBitRate"], "192");
    let aac = jelly().download_as("id", "aac", 128);
    let params = query(&Url::parse(&aac.url).unwrap());
    assert_eq!(params["TranscodingContainer"], "aac");
    assert_eq!(params["Container"], "aac");
    requests();
}

#[test]
fn jellyfin_audiobook_listing_preserves_its_kind_across_storage() {
    fixture([
        jelly_auth(),
        json!({"Items":[{"Id":"book","Name":"Title","RunTimeTicks":60000000}]}),
    ]);
    let books = jelly().audiobooks(5, 20).unwrap();
    let reqs = requests();
    let params = query(reqs[1].url());
    assert_eq!(params["IncludeItemTypes"], "AudioBook");
    assert_eq!(params["StartIndex"], "5");
    assert_eq!(params["Limit"], "20");
    assert_eq!(books[0].id, "book");
    assert!(books[0].audiobook && !books[0].podcast);
    let restored: Track = serde_json::from_value(serde_json::to_value(&books[0]).unwrap()).unwrap();
    assert!(restored.spoken());
}
