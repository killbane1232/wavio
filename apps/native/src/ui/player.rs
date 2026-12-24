use super::*;
use crate::{appearance::LayerKind, lyrics, player::Button as Control, queue::Repeat};

impl Rustio {
    fn heart(&mut self, ui: &mut Ui, r: Rect, t: &Track) {
        if self.account.streams.contains_key(&t.id) {
            return;
        }
        let liked = self.starred(ItemKind::Track, &t.id, t.starred);
        if icon_button(
            ui,
            r,
            if liked { "heart-filled" } else { "heart" },
            25.,
            if liked { GREEN } else { WHITE },
        ) {
            self.star(ItemKind::Track, t.id.clone(), t.starred);
        }
    }

    fn play_icon(&self) -> &'static str {
        if self.starting() || self.status.playing {
            "pause-filled"
        } else {
            "play-filled"
        }
    }

    pub(super) fn mini(&mut self, ui: &mut Ui, r: Rect) {
        let Some(t) = self.account.queue.current().cloned() else {
            return;
        };
        let bg = self
            .cover(t.cover.as_deref())
            .map_or(Color32::from_rgb(63, 79, 80), |(_, color)| {
                color.gamma_multiply(0.65)
            });
        ui.painter().rect_filled(r, 6, bg);
        self.art(
            ui,
            rect(r.left_center() + vec2(34., 0.), 48.),
            t.cover.as_deref(),
            "music",
        );
        let radio = self.is_radio(&t);
        let buttons = self
            .prefs
            .player
            .mini
            .into_iter()
            .filter(|b| b.available(&t, radio))
            .collect::<Vec<_>>();
        let step = if r.width() > 340. { 45. } else { 37. };
        let end = 53. + step * buttons.len() as f32;
        let text = part(r, 72., end);
        label(
            ui,
            text.translate(vec2(0., -11.)),
            &t.title,
            16.,
            true,
            WHITE,
        );
        label(
            ui,
            text.translate(vec2(0., 12.)),
            &t.artist,
            15.,
            false,
            SOFT,
        );
        if hit(ui, part(r, 0., end)).clicked() {
            self.nav.push(Page::Player);
        }
        for (i, &item) in buttons.iter().rev().enumerate() {
            let slot = rect(
                r.right_center() - vec2(51. + step * (0.5 + i as f32), 0.),
                step - 2.,
            );
            let active = self.account.queue.repeat;
            let (glyph, on) = match item {
                Control::Cast => {
                    self.output_picker(ui, slot);
                    continue;
                }
                Control::SeekBackward | Control::SeekForward => {
                    let seconds = match (t.spoken(), item == Control::SeekForward) {
                        (true, true) => 30,
                        (true, false) => -15,
                        (false, true) => 10,
                        (false, false) => -10,
                    };
                    self.podcast_seek(ui, slot, seconds);
                    continue;
                }
                Control::Favorite => {
                    let liked = self.starred(ItemKind::Track, &t.id, t.starred);
                    (if liked { "heart-filled" } else { "heart" }, liked)
                }
                Control::Shuffle => ("shuffle", self.account.queue.shuffle),
                Control::Repeat => (
                    if active == Repeat::One {
                        "repeat-1"
                    } else {
                        "repeat"
                    },
                    active != Repeat::Off,
                ),
                Control::SkipPrevious => ("skip-back-filled", false),
                Control::SkipNext => ("skip-forward-filled", false),
                Control::None => continue,
            };
            if icon_button(ui, slot, glyph, 23., if on { GREEN } else { WHITE }) {
                self.player_button(item, &t);
            }
        }
        if icon_button(
            ui,
            rect(r.right_center() - vec2(27., 0.), 48.),
            self.play_icon(),
            24.,
            WHITE,
        ) {
            self.toggle_play();
        }
        let bar = Rect::from_min_size(r.left_bottom() - vec2(0., 2.), vec2(r.width(), 2.));
        ui.painter().rect_filled(bar, 1, MUTED);
        ui.painter().rect_filled(
            bar.with_max_x(bar.left() + bar.width() * self.progress()),
            1,
            WHITE,
        );
    }

    fn progress(&self) -> f32 {
        (self.status.position / self.duration().max(1.)).clamp(0., 1.) as f32
    }
    fn seekbar(&mut self, ui: &mut Ui, r: Rect) {
        let duration = self.duration();
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        let response = ui.interact(r, id, Sense::click_and_drag());
        let mut fraction = self.progress();
        if duration > 0.
            && let Some(p) = response.interact_pointer_pos()
        {
            fraction = ((p.x - r.left()) / r.width()).clamp(0., 1.);
            if response.clicked() || response.drag_stopped() {
                self.seek(duration * fraction as f64);
            }
        }
        let line = Rect::from_center_size(r.center(), vec2(r.width(), 6.));
        let x = r.left() + r.width() * fraction;
        let peaks = &self.wave.peaks;
        if self.prefs.player.waveform && !peaks.is_empty() {
            let bars = ((r.width() / 3.).floor() as usize).clamp(1, peaks.len());
            for n in 0..bars {
                let peak = *peaks[n * peaks.len() / bars..(n + 1) * peaks.len() / bars]
                    .iter()
                    .max()
                    .unwrap_or(&0);
                let height = 3. + (r.height() - 6.) * f32::from(peak) / 255.;
                let p = r.left_center() + vec2((n as f32 + 0.5) * r.width() / bars as f32, 0.);
                ui.painter().rect_filled(
                    Rect::from_center_size(p, vec2(2., height)),
                    1,
                    if p.x <= x {
                        WHITE
                    } else {
                        Color32::from_gray(99)
                    },
                );
            }
            ui.painter()
                .vline(x, r.y_range(), Stroke::new(1.5_f32, WHITE));
        } else {
            ui.painter().rect_filled(line, 3, Color32::from_gray(85));
            ui.painter().rect_filled(line.with_max_x(x), 3, WHITE);
        }
        if duration > 0. && peaks.is_empty() {
            ui.painter().circle_filled(
                pos2(x.clamp(r.left() + 9., r.right() - 9.), r.center().y),
                9.,
                WHITE,
            );
        }
        let time = r.translate(vec2(0., 30.));
        label(
            ui,
            time,
            &clock((fraction as f64 * duration).round() as u64),
            13.,
            false,
            MUTED,
        );
        if duration > 0. {
            ui.painter().text(
                time.right_center(),
                Align2::RIGHT_CENTER,
                clock(duration as u64),
                font(13., false),
                MUTED,
            );
        }
    }

    fn podcast_seek(&mut self, ui: &mut Ui, r: Rect, seconds: i32) {
        let small = r.width() < 45.;
        let arrow = if seconds < 0 {
            "rotate-ccw"
        } else {
            "rotate-cw"
        };
        icon(ui, r.center(), arrow, if small { 26. } else { 34. }, WHITE);
        center(
            ui,
            r,
            &seconds.abs().to_string(),
            if small { 9. } else { 11. },
            true,
            WHITE,
        );
        if hit(ui, r).clicked() {
            let duration = self.duration();
            let target = (self.status.position + f64::from(seconds)).max(0.);
            self.seek(if duration > 0. {
                target.min(duration)
            } else {
                target
            });
        }
    }

    fn controls(&mut self, ui: &mut Ui, r: Rect, spoken: bool) {
        let mid = r.center();
        let span = (r.width() - 28.) / 2.;
        let prev = rect(mid - vec2(span * 0.55, 0.), 50.);
        let next = rect(mid + vec2(span * 0.55, 0.), 50.);
        let play = rect(mid, r.height().min(r.width() * 0.22));
        let shuffle = self.account.queue.shuffle;
        if spoken {
            if icon_button(
                ui,
                rect(mid - vec2(span, 0.), 42.),
                "skip-back-filled",
                28.,
                WHITE,
            ) {
                self.skip(false);
            }
            self.podcast_seek(ui, prev, -15);
        } else {
            if icon_button(
                ui,
                rect(mid - vec2(span, 0.), 42.),
                "shuffle",
                26.,
                if shuffle { GREEN } else { WHITE },
            ) {
                self.account.queue.set_shuffle(!shuffle);
                self.sync_player(true);
            }
            if icon_button(ui, prev, "skip-back-filled", 34., WHITE) {
                self.skip(false);
            }
        }
        ui.painter().circle_filled(mid, play.width() * 0.5, WHITE);
        if icon_button(
            ui,
            play,
            self.play_icon(),
            play.width() * 0.38,
            Color32::from_rgb(31, 41, 55),
        ) {
            self.toggle_play();
        }
        if spoken {
            self.podcast_seek(ui, next, 30);
            if icon_button(
                ui,
                rect(mid + vec2(span, 0.), 42.),
                "skip-forward-filled",
                28.,
                WHITE,
            ) {
                self.skip(true);
            }
            return;
        }
        if icon_button(ui, next, "skip-forward-filled", 34., WHITE) {
            self.skip(true);
        }
        let repeat = self.account.queue.repeat;
        if icon_button(
            ui,
            rect(mid + vec2(span, 0.), 42.),
            if repeat == Repeat::One {
                "repeat-1"
            } else {
                "repeat"
            },
            26.,
            if repeat == Repeat::Off { WHITE } else { GREEN },
        ) {
            self.account.queue.cycle_repeat();
            self.sync_player(true);
        }
    }

    fn lyrics_view(&mut self, ui: &mut Ui, r: Rect, t: &Track) {
        self.fetch_lyrics(t);
        let Some((_, Some(text))) = &self.lyrics else {
            ui.place(rect(r.center(), 36.), Spinner::new().color(WHITE));
            return;
        };
        let lines = self
            .player_ui
            .lines
            .get_or_insert_with(|| std::sync::Arc::new(lyrics::parse(text)))
            .clone();
        if lines.is_empty() {
            center(ui, r, self.t("player.lyricsUnavailable"), 16., true, WHITE);
            return;
        }
        let current = lyrics::current(&lines, self.status.position);
        let mut body = region(ui, r, ("lyrics", &t.id));
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut body, |ui| {
                ui.add_space(16.);
                for (i, line) in lines.iter().enumerate() {
                    let active = current == Some(i);
                    let next = lines
                        .get(i + 1)
                        .and_then(|l| l.at)
                        .unwrap_or_else(|| self.duration());
                    let layers = self
                        .prefs
                        .appearance
                        .layers(!line.pronunciation.is_empty(), !line.translation.is_empty())
                        .collect::<Vec<_>>();
                    let fill = layers
                        .iter()
                        .filter_map(|layer| {
                            let cues = match layer.kind {
                                LayerKind::Original => &line.cues,
                                LayerKind::Pronunciation => &line.pronunciation_cues,
                                LayerKind::Translation => return None,
                            };
                            (!cues.is_empty()).then_some((layer.lead, layer.kind, cues))
                        })
                        .max_by_key(|(lead, _, _)| *lead);
                    for layer in layers {
                        let value = match layer.kind {
                            LayerKind::Original => &line.text,
                            LayerKind::Translation => &line.translation,
                            LayerKind::Pronunciation => &line.pronunciation,
                        };
                        let cues = fill.filter(|(_, kind, _)| {
                            active && self.prefs.player.karaoke && *kind == layer.kind
                        });
                        let karaoke = cues.is_some();
                        let tint = if karaoke || (current.is_some() && !active) {
                            Color32::from_white_alpha(150)
                        } else {
                            WHITE
                        };
                        let galley = ui.painter().layout(
                            value.clone(),
                            font(layer.size, layer.lead),
                            tint,
                            ui.available_width(),
                        );
                        let (bounds, response) =
                            ui.allocate_exact_size(galley.size(), Sense::click());
                        ui.painter().galley(bounds.min, galley.clone(), tint);
                        if let Some((_, _, cues)) = cues {
                            // Clip the bright copy by the measured glyph widths, one
                            // wrapped row at a time. Never split the UTF-8 string.
                            let mut remaining = lyrics::progress(cues, self.status.position, next);
                            for row in &galley.rows {
                                if remaining <= 0. {
                                    break;
                                }
                                let n = row.char_count_excluding_newline();
                                let col = (remaining as usize).min(n);
                                let x = egui::lerp(
                                    row.x_offset(col)..=row.x_offset((col + 1).min(n)),
                                    remaining.fract(),
                                );
                                let clip = row
                                    .rect()
                                    .with_max_x(row.pos.x + x)
                                    .translate(bounds.min.to_vec2());
                                ui.painter()
                                    .with_clip_rect(clip)
                                    .galley_with_override_text_color(
                                        bounds.min,
                                        galley.clone(),
                                        WHITE,
                                    );
                                remaining -= row.char_count_including_newline() as f32;
                            }
                        }
                        if let Some(at) = line.at
                            && response.clicked()
                        {
                            self.seek(at);
                        }
                        if active && layer.lead {
                            let id = ui.id().with("last_lyric");
                            if ui.data(|d| d.get_temp::<usize>(id)) != Some(i) {
                                response.scroll_to_me(Some(Align::Center));
                                ui.data_mut(|d| d.insert_temp(id, i));
                            }
                        }
                        ui.add_space(4.);
                    }
                    ui.add_space(18.);
                }
                ui.add_space(26.);
            });
    }

    pub(super) fn player(&mut self, ui: &mut Ui, safe: Rect) {
        let Some(track) = self.account.queue.current().cloned() else {
            return;
        };
        let may_read =
            !track.spoken() && !self.is_radio(&track) && self.prefs.player.source != "off";
        if !may_read && *self.nav.page() == Page::Lyrics {
            self.nav.back();
        }
        let is_lyrics = *self.nav.page() == Page::Lyrics;
        let tint = self.cover(track.cover.as_deref()).map_or(TINT, |(_, c)| c);
        let bg = Color32::from_rgb(25, 26, 31);
        ui.painter().rect_filled(ui.max_rect(), 0, bg);
        gradient(
            ui,
            ui.max_rect().with_max_y(safe.top() + safe.height() * 0.76),
            tint,
            bg,
        );
        let mut layout = region(ui, part(safe, 24., 24.), "player");
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(&mut layout, |ui| {
                let h = safe.height().max(510.);
                let header = row(ui, 66.);
                let left = rect(header.left_center() + vec2(20., 0.), 40.);
                let right = rect(header.right_center() - vec2(20., 0.), 40.);
                for p in [left, right] {
                    ui.painter()
                        .circle_filled(p.center(), 20., Color32::from_black_alpha(95));
                }
                if icon_button(ui, left, "chevron-down", 25., WHITE) {
                    self.nav.back();
                }
                if icon_button(ui, right, "ellipsis-vertical", 26., WHITE) {
                    self.nav
                        .open(Sheet::Track(track.clone(), self.account.queue.index()));
                }
                let title = part(header, 50., 50.);
                let source = self.account.queue.source.as_deref().unwrap_or(&track.album);
                let source = match source {
                    "library.allTracks" | "library.downloadedTracks" => self.t(source),
                    "bookmarks" => self.t("player.bookmarks"),
                    "shuffle-library" => self.t("home.shuffleLibrary"),
                    other => other,
                };
                let key = if is_lyrics {
                    "player.lyrics"
                } else if track.audiobook {
                    "home.tabs.audiobooks"
                } else if track.podcast {
                    "home.tabs.podcasts"
                } else if source == track.album && !source.is_empty() {
                    "player.playingFrom.album"
                } else {
                    "player.title"
                };
                center(
                    ui,
                    title.translate(vec2(0., -12.)),
                    &self.t(key).to_uppercase(),
                    12.,
                    true,
                    SOFT,
                );
                center(
                    ui,
                    title.translate(vec2(0., 10.)),
                    if is_lyrics { &track.title } else { source },
                    16.,
                    true,
                    WHITE,
                );
                let extra = (h - 680.).max(0.);
                let lower = 344. + extra * 0.33;
                let area = row(ui, (h - 66. - lower).max(100.));
                if is_lyrics {
                    self.lyrics_view(ui, area, &track);
                } else {
                    let size = (area.width() - 20.).min(area.height()).min(600.);
                    let art = rect(area.center(), size);
                    self.art(
                        ui,
                        art,
                        track.cover.as_deref(),
                        if track.audiobook {
                            "headphones"
                        } else if track.podcast {
                            "podcast"
                        } else {
                            "music"
                        },
                    );
                    if may_read && hit(ui, art).clicked() {
                        self.nav.push(Page::Lyrics);
                    }
                }
                ui.add_space(lower * 0.10);
                let info = row(ui, 68.);
                let name = part(info, 0., if track.spoken() { 0. } else { 50. });
                label(
                    ui,
                    name.translate(vec2(0., -15.)),
                    &track.title,
                    24.,
                    true,
                    WHITE,
                );
                label(
                    ui,
                    name.translate(vec2(0., 15.)),
                    &track.artist,
                    18.,
                    false,
                    SOFT,
                );
                if !track.spoken() && !track.artist_id.is_empty() && hit(ui, name).clicked() {
                    self.nav.list(
                        Query::Artist(track.artist_id.clone()),
                        track.artist.clone(),
                        None,
                    );
                }
                if !track.spoken() {
                    self.heart(ui, rect(info.right_center() - vec2(16., 0.), 44.), &track);
                }
                let quality = row(ui, 31.);
                let rating = self.prefs.player.rating && !track.spoken() && !self.is_radio(&track);
                if rating {
                    let selected = self
                        .account
                        .ratings
                        .get(&track.id)
                        .copied()
                        .unwrap_or(track.rating);
                    for i in 1..=5 {
                        let slot = rect(
                            quality.right_center() - vec2(f32::from(5 - i) * 25. + 12.5, 0.),
                            25.,
                        );
                        if icon_button(
                            ui,
                            slot,
                            if i <= selected { "star-filled" } else { "star" },
                            19.,
                            if i <= selected { GREEN } else { SOFT },
                        ) {
                            self.save_rating(track.id.clone(), if selected == i { 0 } else { i });
                        }
                    }
                }
                let quality = part(quality, 0., if rating { 127. } else { 0. });
                if self.prefs.show_quality && !track.suffix.is_empty() {
                    let mut value = track.suffix.to_uppercase();
                    if track.bitrate > 0 {
                        value.push_str(&format!(" · {} kbps", track.bitrate));
                    }
                    if track.sample_rate > 0 {
                        value.push_str(&format!(" · {} kHz", track.sample_rate as f64 / 1000.));
                    }
                    if rating && quality.width() < 210. {
                        let text = ui.painter().layout(
                            value,
                            font(12., true),
                            SOFT,
                            quality.width().max(40.),
                        );
                        ui.painter().galley(
                            quality.left_center() - vec2(0., text.size().y * 0.5),
                            text,
                            SOFT,
                        );
                    } else {
                        label(ui, quality, &value, 13., true, SOFT);
                    }
                }
                ui.add_space(10.);
                let seek = row(ui, 40.);
                self.seekbar(ui, seek);
                ui.add_space(42.);
                let controls = row(ui, 74.);
                self.controls(ui, controls, track.spoken());
                ui.add_space((lower * 0.90 - 265. - 56.).max(0.));
                let bar = row(ui, 56.);
                let span = bar.width() - 32.;
                let slot = |i: f32| rect(bar.left_center() + vec2(16. + i * span / 3., 0.), 44.);
                if icon_button(
                    ui,
                    slot(0.),
                    "timer",
                    25.,
                    if self.timer.is_some() { GREEN } else { WHITE },
                ) {
                    self.nav.open(Sheet::Timer);
                }
                self.output_picker(ui, slot(1.));
                if track.spoken() {
                    center(
                        ui,
                        slot(2.),
                        &format!("{}×", self.speed),
                        16.,
                        true,
                        if self.speed == 1. { WHITE } else { GREEN },
                    );
                    if hit(ui, slot(2.)).clicked() {
                        self.nav.open(Sheet::Speed);
                    }
                } else if may_read
                    && icon_button(
                        ui,
                        slot(2.),
                        "mic",
                        26.,
                        if is_lyrics { GREEN } else { WHITE },
                    )
                {
                    if is_lyrics {
                        self.nav.back();
                    } else {
                        self.nav.push(Page::Lyrics);
                    }
                }
                if icon_button(ui, slot(3.), "list-music", 26., WHITE) {
                    self.nav.push(Page::Queue);
                }
            });
    }
}
