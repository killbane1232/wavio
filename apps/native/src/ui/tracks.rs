use super::*;
use crate::backend::ServerType;
use crate::queue::MAX_TRACKS;
use rand::{Rng, seq::SliceRandom};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

const ORDER_FIELDS: &[&str] = &[
    "default",
    "addedAt",
    "alphabetical",
    "artist",
    "album",
    "year",
    "duration",
    "playCount",
];

impl Rustio {
    pub(super) fn track_sort_sheet(&mut self, ui: &mut Ui, fields: &[&str]) {
        let (current, reversed) = active_sort(&self.prefs.track_sort, fields);
        let current = current.to_owned();
        for field in fields {
            let r = row(ui, 56.);
            let selected = current == *field;
            let response = hit(ui, r);
            if response.hovered() {
                ui.painter().rect_filled(r, 6, CARD);
            }
            label(
                ui,
                part(r, 16., 40.),
                self.t(&format!("shared.sort.{field}")),
                18.,
                false,
                WHITE,
            );
            if selected {
                icon(
                    ui,
                    r.right_center() - vec2(16., 0.),
                    arrow(reversed),
                    24.,
                    GREEN,
                );
            }
            if response.clicked() {
                let direction = if selected && !reversed && *field != "default" {
                    "Desc"
                } else {
                    "Asc"
                };
                self.prefs.track_sort = format!("{field}{direction}");
                self.save_prefs();
                self.nav.sheet = None;
            }
        }
    }
}

fn active_sort<'a>(sort: &'a str, fields: &[&str]) -> (&'a str, bool) {
    let reversed = sort.ends_with("Desc");
    let field = sort
        .strip_suffix(if reversed { "Desc" } else { "Asc" })
        .unwrap_or("default");
    if field != "default" && fields.contains(&field) {
        (field, reversed)
    } else {
        ("default", false)
    }
}

fn arrow(reversed: bool) -> &'static str {
    if reversed { "arrow-down" } else { "arrow-up" }
}

#[derive(Clone, Default)]
struct Search {
    value: String,
    changed: Option<Instant>,
}

impl Search {
    fn update(&mut self, text: &str, changed: bool, now: Instant) -> Option<Duration> {
        if changed {
            self.changed = Some(now);
        }
        if !text.is_empty()
            && let Some(since) = self.changed
            && let Some(wait) = Duration::from_millis(150).checked_sub(now.duration_since(since))
            && !wait.is_zero()
        {
            return Some(wait);
        }
        self.changed = None;
        self.value = text.trim().to_owned();
        None
    }
}

fn results_key(text: String, saved: &str, fields: &[&str]) -> Query {
    if !text.is_empty() {
        Query::SearchTracks(text)
    } else if active_sort(saved, fields).0 == "default" {
        Query::Tracks
    } else {
        Query::SortedTracks(saved.into())
    }
}

type Plays = HashMap<String, u64>;
fn local_fields(tracks: &[Track], plays: &Plays) -> Vec<&'static str> {
    ORDER_FIELDS
        .iter()
        .copied()
        .filter(|field| match *field {
            "default" | "alphabetical" => true,
            "artist" => tracks.iter().any(|t| !t.artist.trim().is_empty()),
            "album" => tracks.iter().any(|t| !t.album.trim().is_empty()),
            "year" => tracks.iter().any(|t| t.year > 0),
            "duration" => tracks.iter().any(|t| t.duration > 0),
            "playCount" => {
                !plays.is_empty()
                    && tracks
                        .iter()
                        .any(|t| plays.get(&t.id).is_some_and(|n| *n > 0))
            }
            _ => false,
        })
        .collect()
}

// Only the primary value reverses. Missing metadata stays last and album tracks
// keep their disc order when reversing an artist or a year.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Value<T: Ord> {
    Asc(T),
    Desc(Reverse<T>),
    Empty,
}

fn order_local(tracks: &mut [Track], sort: &str, plays: &Plays) {
    let (field, desc) = active_sort(sort, ORDER_FIELDS);
    let text = |value: &str| match value.trim() {
        "" => Value::Empty,
        s if desc => Value::Desc(Reverse(s.to_lowercase())),
        s => Value::Asc(s.to_lowercase()),
    };
    let number = |n: u64| match n {
        0 => Value::Empty,
        _ if desc => Value::Desc(Reverse(n)),
        _ => Value::Asc(n),
    };
    let track = |t: &Track| (t.track == 0, t.track, t.title.to_lowercase());
    let album = |t: &Track| (t.album.trim().is_empty(), t.album.to_lowercase(), track(t));
    match field {
        "alphabetical" => tracks.sort_by_cached_key(|t| text(&t.title)),
        "artist" => tracks.sort_by_cached_key(|t| (text(&t.artist), album(t))),
        "album" => tracks.sort_by_cached_key(|t| (text(&t.album), track(t))),
        "year" => tracks.sort_by_cached_key(|t| (number(t.year.into()), album(t))),
        "duration" => tracks.sort_by_cached_key(|t| (number(t.duration), t.title.to_lowercase())),
        "playCount" => tracks.sort_by_cached_key(|t| {
            (
                number(plays.get(&t.id).copied().unwrap_or(0)),
                t.title.to_lowercase(),
            )
        }),
        _ => {}
    }
}

#[derive(Clone)]
struct LocalList {
    input: Weak<Vec<Track>>,
    fields: Vec<&'static str>,
    play_mark: (usize, String, u64),
    result: Option<(Query, Option<Arc<Vec<Track>>>)>,
}

impl Rustio {
    fn local_list(
        &self,
        tracks: &Arc<Vec<Track>>,
        text: String,
        sortable: bool,
        downloads: bool,
    ) -> (Query, Vec<&'static str>, Option<Arc<Vec<Track>>>) {
        // Keep only one derived result. Replacing the catalog (rescan, logout,
        // new download) invalidates it even if the text and sort are unchanged.
        let id = Id::new("local-track-results");
        let input = Arc::downgrade(tracks);
        let plays = &self.account.play_count;
        let last = if self.prefs.track_sort.starts_with("playCount") && text.is_empty() {
            self.account.history.first().map_or("", |t| &t.id)
        } else {
            ""
        };
        let play_mark = (
            plays.len(),
            last.to_owned(),
            plays.get(last).copied().unwrap_or(0),
        );
        let mut list = self
            .ctx
            .data(|d| d.get_temp::<LocalList>(id))
            .filter(|list| list.input.ptr_eq(&input) && list.play_mark == play_mark)
            .unwrap_or_else(|| LocalList {
                input: input.clone(),
                fields: if sortable {
                    local_fields(tracks, plays)
                } else {
                    Vec::new()
                },
                play_mark,
                result: None,
            });
        let mut key = results_key(text, &self.prefs.track_sort, &list.fields);
        if key == Query::Tracks && downloads {
            key = Query::Downloads;
        }
        if list.result.as_ref().is_none_or(|(q, _)| *q != key) {
            let rows = if key == Query::Tracks {
                Some(tracks.clone())
            } else {
                let base = tracks.clone();
                let q = key.clone();
                let counts = if matches!(&key, Query::SortedTracks(sort) if sort.starts_with("playCount"))
                {
                    plays.clone()
                } else {
                    Plays::new()
                };
                let mark = list.play_mark.clone();
                self.jobs.run(
                    Group::Browse,
                    move || {
                        let rows = match &q {
                            Query::SearchTracks(text) => {
                                let mut rows = crate::library::search(&base, text);
                                if downloads {
                                    order_local(&mut rows, "alphabeticalAsc", &counts);
                                }
                                rows
                            }
                            Query::Downloads => {
                                // The download store is ordered by file date while the
                                // original offline list defaults to song title.
                                let mut rows = base.as_ref().clone();
                                order_local(&mut rows, "alphabeticalAsc", &counts);
                                rows
                            }
                            Query::SortedTracks(sort) => {
                                let mut rows = base.as_ref().clone();
                                order_local(&mut rows, sort, &counts);
                                rows
                            }
                            _ => unreachable!(),
                        };
                        (q, Arc::new(rows))
                    },
                    move |app, (q, rows)| {
                        app.ctx.data_mut(|d| {
                            if let Some(mut current) = d.get_temp::<LocalList>(id)
                                && current.input.ptr_eq(&input)
                                && current.play_mark == mark
                                && let Some((active, output)) = &mut current.result
                                && *active == q
                            {
                                *output = Some(rows);
                                d.insert_temp(id, current);
                            }
                        });
                    },
                );
                None
            };
            list.result = Some((key.clone(), rows));
            self.ctx.data_mut(|d| d.insert_temp(id, list.clone()));
        }
        (key, list.fields, list.result.and_then(|(_, rows)| rows))
    }
}

impl Rustio {
    fn tracks_header(&mut self, ui: &mut Ui, source: &str) -> Option<String> {
        let bounds = ui.max_rect().expand2(vec2(24., 0.));
        let paint = Painter::new(ui.ctx().clone(), ui.layer_id(), bounds);
        paint.rect_filled(bounds, 0, Color32::BLACK);
        paint.rect_filled(bounds.with_max_y(bounds.top() + 132.), 0, CARD);
        ui.add_space(16.);
        let title = row(ui, 44.);
        if icon_button(
            ui,
            rect(title.left_center() + vec2(12., 0.), 42.),
            "arrow-left",
            24.,
            WHITE,
        ) {
            self.nav.back();
            return None;
        }
        label(ui, part(title, 40., 0.), self.t(source), 20., true, WHITE);
        ui.add_space(8.);
        let bar = row(ui, 40.);
        icon(ui, bar.left_center() + vec2(22., 0.), "search", 20., WHITE);
        let input = TextEdit::singleline(&mut self.nav.filter)
            .hint_text(RichText::new(self.strings.t("library.search.inputPlaceholder")).color(SOFT))
            .frame(false)
            .font(font(18., false))
            .text_color(WHITE)
            .margin(0)
            .vertical_align(Align::Center)
            .desired_width(bar.width());
        let search = ui.place(part(bar, 42., 40.), input);
        if !self.nav.filter.is_empty()
            && icon_button(
                ui,
                rect(bar.right_center() - vec2(22., 0.), 38.),
                "x",
                20.,
                WHITE,
            )
        {
            self.nav.filter.clear();
        }
        ui.add_space(48.);
        let (value, wait) = ui.ctx().data_mut(|d| {
            let state = d.get_temp_mut_or_default::<Search>(ui.id().with("track-search"));
            let delay = state.update(&self.nav.filter, search.changed(), Instant::now());
            (state.value.clone(), delay)
        });
        if let Some(wait) = wait {
            ui.ctx().request_repaint_after(wait);
        }
        Some(value)
    }

    pub(super) fn all_tracks(&mut self, ui: &mut Ui, downloads: bool) {
        let source = if downloads {
            "library.downloadedTracks"
        } else {
            "library.allTracks"
        };
        let Some(text) = self.tracks_header(ui, source) else {
            return;
        };
        let Some(catalog) = &self.catalog else { return };
        let sortable = self
            .client()
            .is_none_or(|c| c.kind() == ServerType::Jellyfin);
        let offline = downloads || (self.offline && catalog.client.is_some());
        let local = offline || catalog.client.is_none();
        let (key, fields, local_rows) = if local {
            let base = if offline {
                &catalog.downloads
            } else {
                &catalog.tracks
            };
            self.local_list(base, text, sortable, offline)
        } else {
            // A partial page can only be sorted at the server.
            let fields = if sortable {
                ORDER_FIELDS.to_vec()
            } else {
                Vec::new()
            };
            (
                results_key(text, &self.prefs.track_sort, &fields),
                fields,
                None,
            )
        };
        let page = if local {
            None
        } else {
            self.listing(key.clone())
        };
        let tracks = page
            .as_ref()
            .map(|p| &p.music.tracks)
            .or(local_rows.as_deref());
        let more = page.as_ref().is_some_and(|p| p.more);
        let searching = matches!(key, Query::SearchTracks(_));
        let scope = ui.id().with("track-results");
        let reset = self.ctx.data_mut(|d| {
            let next = (local, key.clone());
            let previous = d.get_temp::<(bool, Query)>(scope);
            d.insert_temp(scope, next.clone());
            previous.as_ref() != Some(&next)
        });
        let mut scroll = ScrollArea::vertical()
            .id_salt(scope)
            .auto_shrink([false, false])
            .scroll_bar_visibility(scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if reset {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            ui.set_width(ui.available_width());
            let options = if searching {
                &[][..]
            } else {
                fields.as_slice()
            };
            if self.tracks_controls(ui, source, options, tracks.map(Vec::len), more)
                && let Some(rows) = tracks
            {
                let sort = match &key {
                    Query::SortedTracks(order) => order.as_str(),
                    _ => "",
                };
                self.start_tracks(source, rows, !local && !searching, sort);
            }
            ui.add_space(16.);
            if let Some(rows) = tracks {
                if rows.is_empty() {
                    self.message(
                        ui,
                        if offline && !searching {
                            "offlineDownloads.empty"
                        } else {
                            "shared.noData"
                        },
                    );
                } else {
                    self.track_rows(ui, rows, source, None);
                    if more
                        && ui.next_widget_position().y
                            < ui.clip_rect().bottom() + ui.clip_rect().height() / 2.
                    {
                        if let Some(error) = self.errors.get(&key) {
                            if action(ui, "refresh-cw", error) {
                                self.fetch(key.clone(), rows.len());
                            }
                        } else {
                            self.fetch(key.clone(), rows.len());
                            self.loading(ui, &key);
                        }
                    }
                }
            } else if !local && self.errors.contains_key(&key) {
                self.loading(ui, &key);
            } else {
                for i in 0..16 {
                    let r = row(ui, 76.);
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let color = Color32::from_gray(44 - i * 2);
                    ui.painter()
                        .rect_filled(rect(r.left_center() + vec2(30., 0.), 60.), 5, color);
                    for (dy, factor) in [(-12., 0.8), (12., 0.52)] {
                        let size = vec2((r.width() - 98.).max(0.) * factor, 12.);
                        ui.painter().rect_filled(
                            Rect::from_min_size(r.left_center() + vec2(74., dy - 6.), size),
                            4,
                            color,
                        );
                    }
                }
            }
            ui.add_space(32.);
        });
    }

    fn tracks_controls(
        &mut self,
        ui: &mut Ui,
        source: &str,
        fields: &[&'static str],
        count: Option<usize>,
        more: bool,
    ) -> bool {
        let r = row(ui, 48.);
        if !fields.is_empty() {
            let (field, desc) = active_sort(&self.prefs.track_sort, fields);
            let area = part(r, 0., 120.);
            icon(
                ui,
                area.left_center() + vec2(8., 0.),
                arrow(desc),
                16.,
                WHITE,
            );
            label(
                ui,
                part(area, 24., 0.),
                self.t(&format!("shared.sort.{field}")),
                16.,
                true,
                WHITE,
            );
            if hit(ui, area).clicked() {
                self.nav.open(Sheet::TrackSort(fields.to_vec()));
            }
        }
        let queue = &self.account.queue;
        let active = queue.current().is_some() && queue.source.as_deref() == Some(source);
        let shuffled = queue.shuffle_for(source);
        let toggle = rect(r.right_center() - vec2(76., 0.), 44.);
        if icon_button(
            ui,
            toggle,
            "shuffle",
            24.,
            if shuffled { GREEN } else { WHITE },
        ) {
            self.account.queue.set_source_shuffle(source, !shuffled);
            if active {
                self.sync_player(true);
            } else {
                self.persist();
            }
        }
        let play = rect(r.right_center() - vec2(24., 0.), 48.);
        let preparing = self.ctx.data(|d| {
            d.get_temp::<Weak<()>>(Id::new(source))
                .and_then(|job| job.upgrade())
                .is_some()
        });
        let enabled = active || count.is_some_and(|n| n > 0) && !preparing;
        ui.painter().circle_filled(
            play.center(),
            24.,
            if enabled {
                GREEN
            } else {
                GREEN.gamma_multiply(0.45)
            },
        );
        let symbol = if active && self.status.playing {
            "pause-filled"
        } else {
            "play-filled"
        };
        if preparing && !active {
            ui.place(rect(play.center(), 24.), Spinner::new().color(WHITE));
        } else {
            icon(ui, play.center(), symbol, 24., WHITE);
            let mut action = hit(ui, play);
            if let Some(total) = count
                && !more
            {
                action = action.on_hover_text(self.song_count(total));
            }
            if action.clicked() && enabled {
                if active {
                    self.toggle_play();
                } else {
                    return true;
                }
            }
        }
        false
    }
}

impl Rustio {
    pub(super) fn shuffle_library(&mut self) {
        let Some(catalog) = &self.catalog else { return };
        let local = catalog.client.is_none() || self.offline;
        let tracks = if self.offline && catalog.client.is_some() {
            catalog.downloads.clone()
        } else {
            catalog.tracks.clone()
        };
        if local && tracks.is_empty() {
            self.tell(self.t("home.playErrorMessage").to_owned());
            return;
        }
        let source = "shuffle-library";
        self.account.queue.set_source_shuffle(source, true);
        self.start_tracks(source, &tracks, !local, "");
    }

    fn start_tracks(&mut self, source: &'static str, songs: &[Track], browse: bool, sort: &str) {
        let shuffle = self.account.queue.shuffle_for(source);
        if browse && let Some(client) = self.client().cloned() {
            let page = self.nav.page().clone();
            let start = self.account.queue.current().map(|t| t.id.clone());
            let prior_source = self.account.queue.source.clone();
            let preference = self.prefs.track_sort.clone();
            let order = sort.to_owned();
            let seed = songs.iter().take(MAX_TRACKS).cloned().collect();
            let task = Arc::new(());
            self.ctx
                .data_mut(|d| d.insert_temp(Id::new(source), Arc::downgrade(&task)));
            self.jobs.run(
                Group::Browse,
                move || {
                    queue_window(
                        shuffle,
                        seed,
                        || client.random_songs(500),
                        |offset| client.track_page("", &order, offset, 500),
                    )
                },
                move |app, result| {
                    let _guard = task;
                    // A later track selection, search, or route change takes precedence.
                    if app.nav.page() != &page
                        || app.account.queue.current().map(|t| &t.id) != start.as_ref()
                        || app.account.queue.source != prior_source
                        || app.prefs.track_sort != preference
                        || app.account.queue.shuffle_for(source) != shuffle
                        || app.offline
                        || (!matches!(page, Page::Home) && !app.nav.filter.trim().is_empty())
                    {
                        return;
                    }
                    match result {
                        Ok(tracks) if !tracks.is_empty() => {
                            app.play_list_window(source, tracks, shuffle)
                        }
                        _ => app.tell(app.t("home.playErrorMessage").to_owned()),
                    }
                },
            );
        } else {
            let tracks = if shuffle && songs.len() > MAX_TRACKS {
                songs
                    .choose_multiple(&mut rand::thread_rng(), MAX_TRACKS)
                    .cloned()
                    .collect()
            } else {
                songs.iter().take(MAX_TRACKS).cloned().collect()
            };
            self.play_list_window(source, tracks, shuffle);
        }
    }

    fn play_list_window(&mut self, source: &str, tracks: Vec<Track>, shuffle: bool) {
        if tracks.is_empty() {
            return;
        }
        let start = if shuffle {
            rand::thread_rng().gen_range(0..tracks.len())
        } else {
            0
        };
        self.play(tracks, start, Some(source.into()), Some(shuffle));
    }
}

type PageResult = Result<Vec<Track>, String>;

fn queue_window(
    shuffle: bool,
    mut ordered: Vec<Track>,
    mut random: impl FnMut() -> PageResult,
    mut page: impl FnMut(usize) -> PageResult,
) -> PageResult {
    if shuffle {
        let mut ids = HashSet::new();
        let mut tracks = Vec::new();
        for _ in 0..3 {
            let Ok(draw) = random() else { break };
            let before = tracks.len();
            tracks.extend(
                draw.into_iter()
                    .filter(|t| ids.insert(t.id.clone()))
                    .take(MAX_TRACKS - before),
            );
            if tracks.len() == before || tracks.len() == MAX_TRACKS {
                break;
            }
        }
        if !tracks.is_empty() {
            return Ok(tracks);
        }
    }
    // A short page does not mean we've exhausted a server-side limit.
    while ordered.len() < MAX_TRACKS {
        let more = page(ordered.len())?;
        if more.is_empty() {
            break;
        }
        ordered.extend(more);
    }
    ordered.truncate(MAX_TRACKS);
    Ok(ordered)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn song(id: &str, artist: &str, track: u32) -> Track {
        Track {
            id: id.into(),
            title: id.into(),
            artist: artist.into(),
            track,
            ..Default::default()
        }
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn downloads_default_to_title_order_and_discard_a_previous_search() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().to_owned(), "en");
        let first = Arc::new(vec![song("old", "group", 1)]);
        let current = Arc::new(vec![song("Z", "group", 1), song("A", "other", 2)]);
        let receive = |app: &mut Rustio| {
            let finish = app.jobs.rx.recv_timeout(Duration::from_secs(3)).unwrap();
            finish(app);
        };
        assert!(
            app.local_list(&first, "group".into(), true, true)
                .2
                .is_none()
        );
        assert!(
            app.local_list(&current, String::new(), true, true)
                .2
                .is_none()
        );
        receive(&mut app);
        receive(&mut app);
        let (key, _, rows) = app.local_list(&current, String::new(), true, true);
        assert_eq!(key, Query::Downloads);
        assert_eq!(ids(&rows.unwrap()), ["A", "Z"]);
        assert!(
            app.local_list(&current, "GROUP".into(), true, true)
                .2
                .is_none()
        );
        receive(&mut app);
        let (_, _, rows) = app.local_list(&current, "GROUP".into(), true, true);
        assert_eq!(ids(&rows.unwrap()), ["Z"]);
    }

    #[test]
    fn search_debounces_changes_and_clears_immediately() {
        let start = Instant::now();
        let mut search = Search::default();
        for (ms, text) in [(0, "q"), (90, "qu")] {
            assert!(
                search
                    .update(text, true, start + Duration::from_millis(ms))
                    .is_some()
            );
        }
        assert_eq!(
            search.update("qu", false, start + Duration::from_millis(220)),
            Some(Duration::from_millis(20))
        );
        assert!(search.value.is_empty());
        assert_eq!(
            search.update("qu", false, start + Duration::from_millis(240)),
            None
        );
        assert_eq!(search.value, "qu");
        assert_eq!(
            search.update("", true, start + Duration::from_millis(250)),
            None
        );
        assert!(search.value.is_empty());
    }

    #[test]
    fn unsupported_sorts_and_search_leave_saved_order_alone() {
        let saved = "artistDesc";
        assert_eq!(results_key(String::new(), saved, &[]), Query::Tracks);
        assert_eq!(
            results_key(String::new(), "defaultDesc", ORDER_FIELDS),
            Query::Tracks
        );
        assert_eq!(
            results_key("air".into(), saved, ORDER_FIELDS),
            Query::SearchTracks("air".into())
        );
        assert_eq!(
            results_key(String::new(), saved, ORDER_FIELDS),
            Query::SortedTracks(saved.into())
        );
    }

    #[test]
    fn descending_artist_keeps_track_numbers_ascending_and_missing_values_last() {
        let mut rows = vec![
            song("A", "", 0),
            song("B", "Юг", 2),
            song("C", "Б", 1),
            song("D", "юг", 1),
        ];
        let plays = Plays::from([("C".into(), 5), ("A".into(), 3)]);
        assert_eq!(
            local_fields(&rows, &plays),
            ["default", "alphabetical", "artist", "playCount"]
        );
        order_local(&mut rows, "artistDesc", &plays);
        assert_eq!(ids(&rows), ["D", "B", "C", "A"]);
        order_local(&mut rows, "playCountAsc", &plays);
        assert_eq!(ids(&rows), ["A", "C", "B", "D"]);
        order_local(&mut rows, "playCountDesc", &plays);
        assert_eq!(ids(&rows), ["C", "A", "B", "D"]);
    }

    #[test]
    fn unavailable_random_uses_ordered_pages_after_the_existing_seed() {
        let mut offsets = vec![];
        let tracks = queue_window(
            true,
            vec![song("A", "", 0)],
            || Err("unsupported".into()),
            |offset| {
                offsets.push(offset);
                Ok(match offset {
                    1 => vec![song("B", "", 0)],
                    2 => vec![song("C", "", 0), song("D", "", 0)],
                    _ => vec![],
                })
            },
        )
        .unwrap();
        assert_eq!(ids(&tracks), ["A", "B", "C", "D"]);
        assert_eq!(offsets, [1, 2, 4]);
    }

    #[test]
    fn random_draws_are_distinct_bounded_and_do_not_mix_in_the_seed() {
        let mut attempts = 0;
        let tracks = queue_window(
            true,
            vec![song("seed", "", 0)],
            || {
                attempts += 1;
                Ok(vec![song("A", "", 0), song("B", "", 0), song("A", "", 0)])
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(attempts, 2);
        assert_eq!(ids(&tracks), ["A", "B"]);
        let tracks = queue_window(
            false,
            vec![],
            || unreachable!(),
            |_| Ok(vec![Track::default(); 350]),
        )
        .unwrap();
        assert_eq!(tracks.len(), MAX_TRACKS);
    }
}
