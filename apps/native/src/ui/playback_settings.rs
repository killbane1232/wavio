use super::{
    appearance::setting,
    settings::{info, section_title, settings_link},
    *,
};
use crate::player::{Button as Control, Panel};

impl Panel {
    fn prefix(self) -> &'static str {
        match self {
            Self::Queue => "settings.playbackSettings.queueSync",
            Self::Lyrics => "settings.displaySettings.lyricsSource",
            Self::Mini => "settings.playbackSettings.floatingPlayerControls",
            Self::Notification => "settings.playbackSettings.mediaControls",
            Self::ClearWaves => "settings.playbackSettings.waveformCache",
            Self::Bitrate => "settings.streamingSettings.audioQuality",
            Self::CellularBitrate => "settings.streamingSettings.cellularAudioQuality",
            Self::Format => "settings.streamingSettings.streamingFormat",
            Self::CellularFormat => "settings.streamingSettings.cellularStreamingFormat",
            Self::ReplayGain => "settings.streamingSettings.replayGain",
            #[cfg(target_os = "macos")]
            Self::Equalizer => "settings.playbackSettings.equalizer",
        }
    }

    fn options(self) -> &'static [&'static str] {
        match self {
            Self::Queue => &["server", "local", "off"],
            Self::Lyrics => &["off", "server", "all"],
            Self::Bitrate | Self::CellularBitrate => &["0", "64", "96", "128", "192", "256", "320"],
            Self::Format => &["raw", "flac", "opus", "mp3", "aac"],
            Self::CellularFormat => &["same", "raw", "flac", "opus", "mp3", "aac"],
            Self::ReplayGain => &["off", "track", "album"],
            _ => &[],
        }
    }
}

fn gain_control(ui: &mut Ui, title: &str, level: &mut i8, limit: i8, value: &str) -> bool {
    let title = ui.painter().layout(
        title.into(),
        font(15., false),
        WHITE,
        (ui.available_width() - 139.).max(40.),
    );
    let r = row(ui, (title.size().y + 16.).max(54.));
    let c = r.right_center() - vec2(65., 0.);
    ui.painter().galley(
        r.left_center() - vec2(0., title.size().y * 0.5),
        title,
        WHITE,
    );
    center(
        ui,
        Rect::from_center_size(c, vec2(64., 40.)),
        value,
        15.,
        true,
        WHITE,
    );
    for delta in [-1, 1] {
        let change = (*level).saturating_add(delta).clamp(-limit, limit);
        let b = rect(c + vec2(f32::from(delta) * 49., 0.), 34.);
        ui.painter().circle_filled(b.center(), 16., CARD);
        center(
            ui,
            b,
            if delta < 0 { "−" } else { "+" },
            21.,
            false,
            if change == *level { MUTED } else { WHITE },
        );
        if hit(ui, b).clicked() && change != *level {
            *level = change;
            return true;
        }
    }
    false
}

impl Rustio {
    fn choice(&self, panel: Panel) -> String {
        let s = &self.prefs.sound;
        match panel {
            Panel::Queue => s.queue_sync.clone(),
            Panel::Lyrics => self.prefs.player.source.clone(),
            Panel::Bitrate => s.bitrate.to_string(),
            Panel::CellularBitrate => s.cellular_bitrate.to_string(),
            Panel::Format => s.format.clone(),
            Panel::CellularFormat => s.cellular_format.clone(),
            Panel::ReplayGain => s.gain.clone(),
            _ => String::new(),
        }
    }
    fn choice_label(&self, panel: Panel, value: &str) -> String {
        let key = match panel {
            Panel::Queue => format!("settings.playbackSettings.queueSyncOptions.{value}.label"),
            Panel::Lyrics => format!("settings.displaySettings.lyricsSourceOptions.{value}"),
            Panel::Bitrate | Panel::CellularBitrate => {
                return if value == "0" {
                    self.t("settings.streamingSettings.audioQualityOriginal")
                        .to_owned()
                } else {
                    self.t("settings.streamingSettings.audioQualityKbps")
                        .replace("{{bitrate}}", value)
                };
            }
            Panel::Format | Panel::CellularFormat => {
                format!("settings.streamingSettings.streamingFormatOptions.{value}")
            }
            Panel::ReplayGain => format!("settings.streamingSettings.replayGainModes.{value}"),
            Panel::Mini => format!("settings.playbackSettings.floatingPlayerActions.{value}"),
            Panel::Notification => {
                format!("settings.playbackSettings.mediaControlsButtons.{value}")
            }
            _ => return String::new(),
        };
        self.t(&key).to_owned()
    }
    fn choose_playback(&mut self, panel: Panel, value: &str) {
        if !panel.options().contains(&value) {
            return;
        }
        let s = &mut self.prefs.sound;
        match panel {
            Panel::Queue => s.queue_sync = value.into(),
            Panel::Lyrics => {
                self.prefs.player.source = value.into();
                self.clear_lyrics();
            }
            Panel::Bitrate => s.bitrate = value.parse().unwrap_or_default(),
            Panel::CellularBitrate => s.cellular_bitrate = value.parse().unwrap_or_default(),
            Panel::Format => s.format = value.into(),
            Panel::CellularFormat => s.cellular_format = value.into(),
            Panel::ReplayGain => s.gain = value.into(),
            _ => return,
        }
        if panel != Panel::Lyrics {
            self.apply_sound()
        }
        self.save_prefs();
        self.nav.sheet = None;
    }
    fn playback_link(&mut self, ui: &mut Ui, panel: Panel, icon: &str) {
        let summary = match panel {
            Panel::Mini | Panel::Notification => {
                let slots = if panel == Panel::Mini {
                    self.prefs.player.mini
                } else {
                    self.prefs.player.media
                };
                slots
                    .iter()
                    .map(|b| self.choice_label(panel, b.key()))
                    .collect::<Vec<_>>()
                    .join(" · ")
            }
            #[cfg(target_os = "macos")]
            Panel::Equalizer => self
                .t("settings.playbackSettings.equalizerAction")
                .to_owned(),
            Panel::ClearWaves => self
                .t("settings.playbackSettings.waveformCacheDescription")
                .to_owned(),
            _ => {
                let v = self.choice(panel);
                if panel.options().contains(&v.as_str()) {
                    self.choice_label(panel, &v)
                } else {
                    v
                }
            }
        };
        if settings_link(
            ui,
            icon,
            self.t(&format!("{}Label", panel.prefix())),
            &summary,
        ) {
            self.nav.open(Sheet::Playback(panel))
        }
    }
    pub(super) fn playback_settings(&mut self, ui: &mut Ui) -> bool {
        section_title(ui, self.t("settings.playbackSettings.title"));
        let mut changed = setting(
            ui,
            &self.strings,
            "playbackSettings.endlessPlayback",
            &mut self.prefs.sound.endless,
        );
        let jelly = self.login.profile.source == Source::Jellyfin;
        if self.client().is_some() && !jelly {
            self.playback_link(ui, Panel::Queue, "list-music");
        }
        #[cfg(target_os = "macos")]
        self.playback_link(ui, Panel::Equalizer, "audio-lines");
        #[cfg(target_os = "android")]
        if settings_link(
            ui,
            "audio-lines",
            self.t("settings.playbackSettings.equalizerLabel"),
            self.t("settings.playbackSettings.equalizerDescription"),
        ) && !crate::audio::equalizer()
        {
            self.tell(
                self.t("settings.playbackSettings.equalizerErrorMessage")
                    .to_owned(),
            );
        }
        self.playback_link(ui, Panel::Lyrics, "mic");
        if self.prefs.player.source != "off" {
            changed |= setting(
                ui,
                &self.strings,
                "displaySettings.lyricsKeepScreenOn",
                &mut self.prefs.player.keep_on,
            );
            changed |= setting(
                ui,
                &self.strings,
                "displaySettings.karaokeWordFill",
                &mut self.prefs.player.karaoke,
            );
        }
        changed |= setting(
            ui,
            &self.strings,
            "playbackSettings.playerAudioQuality",
            &mut self.prefs.show_quality,
        );
        changed |= setting(
            ui,
            &self.strings,
            "playbackSettings.playerRating",
            &mut self.prefs.player.rating,
        );
        self.playback_link(ui, Panel::Mini, "play-filled");
        if cfg!(target_os = "android") {
            self.playback_link(ui, Panel::Notification, "audio-lines");
        }
        changed |= setting(
            ui,
            &self.strings,
            "playbackSettings.waveformSeekbar",
            &mut self.prefs.player.waveform,
        );
        self.playback_link(ui, Panel::ClearWaves, "trash");
        if self.client().is_some() {
            changed |= toggle(
                ui,
                self.strings
                    .t("settings.integrations.listenbrainz.scrobbling.title"),
                &mut self.prefs.scrobble,
            );
        }
        if settings_link(
            ui,
            "audio-lines",
            self.t("player.playbackSpeed"),
            &format!("{}×", self.speed),
        ) {
            self.nav.open(Sheet::Speed);
        }
        let timer = self.timer.map_or_else(
            || self.t("player.sleepTimerOff").to_owned(),
            |t| clock(t.saturating_duration_since(Instant::now()).as_secs()),
        );
        if settings_link(ui, "timer", self.t("player.sleepTimer"), &timer) {
            self.nav.open(Sheet::Timer);
        }
        section_title(ui, self.t("settings.streamingSettings.title"));
        if self.client().is_some() {
            for panel in [
                Panel::Bitrate,
                Panel::CellularBitrate,
                Panel::Format,
                Panel::CellularFormat,
            ] {
                self.playback_link(ui, panel, "audio-lines");
            }
        }
        if !jelly {
            self.playback_link(ui, Panel::ReplayGain, "audio-lines");
            let title = self
                .t("settings.streamingSettings.replayGainPreampLabel")
                .to_owned();
            let value = self
                .t("settings.streamingSettings.replayGainPreampValue")
                .replace("{{db}}", &self.prefs.sound.preamp.to_string());
            if ui
                .add_enabled_ui(self.prefs.sound.gain != "off", |ui| {
                    gain_control(ui, &title, &mut self.prefs.sound.preamp, 15, &value)
                })
                .inner
            {
                self.apply_sound();
                changed = true;
            }
            info(
                ui,
                self.t("settings.streamingSettings.replayGainPreampDescription"),
            );
        }
        changed
    }

    fn control_picker(&mut self, ui: &mut Ui, panel: Panel) {
        let mini = panel == Panel::Mini;
        let (options, mut slots, labels) = if mini {
            (
                Control::MINI.as_slice(),
                self.prefs.player.mini,
                ["floatingPlayerAction1", "floatingPlayerAction2"],
            )
        } else {
            (
                Control::MEDIA.as_slice(),
                self.prefs.player.media,
                ["mediaControlsLeft", "mediaControlsRight"],
            )
        };
        let preview = row(ui, 68.);
        ui.painter().rect_filled(preview, 14, CARD);
        let span = (preview.width() - 56.) / 4.;
        let item = |n: f32| preview.left_center() + vec2(28. + n * span, 0.);
        let pos = if mini {
            [item(2.), item(3.)]
        } else {
            [item(0.), item(4.)]
        };
        let play = if mini { item(4.) } else { item(2.) };
        if mini {
            let art = rect(item(0.), 36.);
            ui.painter().rect_filled(art, 5, INK);
            icon(ui, art.center(), "music", 18., MUTED);
            for (offset, width) in [(-6., span * 0.95), (6., span * 0.65)] {
                ui.painter().rect_filled(
                    Rect::from_min_size(item(0.) + vec2(26., offset), vec2(width, 4.)),
                    2,
                    MUTED,
                );
            }
        } else {
            icon(ui, item(1.), "skip-back-filled", 20., WHITE);
            icon(ui, item(3.), "skip-forward-filled", 20., WHITE);
        }
        ui.painter().circle_filled(play, 20., WHITE);
        icon(ui, play, "play-filled", 18., INK);
        for (at, b) in pos.into_iter().zip(slots) {
            let name = match b {
                Control::Cast => "cast",
                Control::Favorite => "heart",
                Control::Repeat => "repeat",
                Control::Shuffle => "shuffle",
                Control::SkipPrevious => "skip-back-filled",
                Control::SkipNext => "skip-forward-filled",
                Control::SeekBackward => "rotate-ccw",
                Control::SeekForward => "rotate-cw",
                Control::None => {
                    ui.painter()
                        .rect_stroke(rect(at, 24.), 6, (1., MUTED), StrokeKind::Inside);
                    continue;
                }
            };
            icon(ui, at, name, 23., WHITE);
            if matches!(b, Control::SeekBackward | Control::SeekForward) {
                center(ui, rect(at, 16.), "10", 8., true, WHITE);
            }
        }
        for (i, key) in labels.iter().enumerate() {
            section_title(ui, self.t(&format!("settings.playbackSettings.{key}Label")));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                for &option in options {
                    if chip(
                        ui,
                        &self.choice_label(panel, option.key()),
                        slots[i] == option,
                    ) {
                        Control::set(&mut slots, i, option);
                        if mini {
                            self.prefs.player.mini = slots
                        } else {
                            self.prefs.player.media = slots
                        }
                        self.save_prefs();
                    }
                }
            });
        }
    }

    pub(super) fn playback_panel(&mut self, ui: &mut Ui, panel: Panel) {
        if panel == Panel::ClearWaves {
            section_title(
                ui,
                self.t("settings.playbackSettings.waveformCacheConfirmTitle"),
            );
            info(
                ui,
                self.t("settings.playbackSettings.waveformCacheConfirmDescription"),
            );
            if button(ui, self.t("settings.cacheSettings.clearAction")) {
                self.clear_waves();
                self.nav.sheet = None;
            }
            if action(ui, "x", self.t("shared.cancel")) {
                self.nav.sheet = None;
            }
            return;
        }
        section_title(ui, self.t(&format!("{}Label", panel.prefix())));
        #[cfg(target_os = "macos")]
        if panel == Panel::Equalizer {
            let mut dirty = false;
            for (index, hz) in crate::sound::BANDS.iter().enumerate() {
                let db = &mut self.prefs.sound.eq[index];
                let value = format!("{db:+} dB");
                dirty |= gain_control(ui, &format!("{hz} Hz"), db, 12, &value);
            }
            if action(
                ui,
                "refresh-cw",
                self.t("settings.integrations.musicbrainz.reset.action"),
            ) {
                self.prefs.sound.eq = [0; 5];
                dirty = true;
            }
            if dirty {
                self.apply_sound();
                self.save_prefs();
            }
            return;
        }
        info(ui, self.t(&format!("{}Description", panel.prefix())));
        if matches!(panel, Panel::Mini | Panel::Notification) {
            self.control_picker(ui, panel);
            return;
        }
        let selected = self.choice(panel);
        for &value in panel.options() {
            let name = self.choice_label(panel, value);
            let icon = if value == selected {
                "check"
            } else {
                "chevron-right"
            };
            let clicked = if panel == Panel::Queue {
                settings_link(
                    ui,
                    icon,
                    &name,
                    self.t(&format!(
                        "settings.playbackSettings.queueSyncOptions.{value}.description"
                    )),
                )
            } else {
                action(ui, icon, &name)
            };
            if clicked {
                self.choose_playback(panel, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_survive_restart_with_an_old_preferences_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("preferences.json"),
            r#"{"language":"ru","create_tab":false,"radio":false}"#,
        )
        .unwrap();
        let launch = || Rustio::new(Context::default(), dir.path().to_owned(), "en");
        let mut app = launch();
        assert_eq!(app.prefs.language, "ru");
        assert!(!app.prefs.radio);
        app.prefs.player.rating = true;
        app.prefs.appearance.podcasts = false;
        app.prefs.downloads.wifi_only = true;
        app.choose_playback(Panel::Lyrics, "off");
        app.choose_playback(Panel::CellularFormat, "aac");
        app.choose_playback(Panel::Bitrate, "256");
        app.choose_playback(Panel::CellularBitrate, "96");
        drop(app);
        let app = launch();
        assert_eq!(app.prefs.sound.stream(true), ("aac".into(), 96));
        assert_eq!(app.prefs.sound.stream(false), ("raw".into(), 256));
        assert_eq!(app.prefs.player.source, "off");
        assert!(app.prefs.player.rating && app.prefs.downloads.wifi_only);
        assert!(!app.prefs.appearance.podcasts);
        assert!(!app.prefs.create_tab);
    }
    #[test]
    fn all_panels_render_with_localized_choices() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Rustio::new(ctx.clone(), dir.path().to_owned(), "ru");
        for panel in [
            Panel::Queue,
            Panel::Lyrics,
            Panel::Mini,
            Panel::Notification,
            Panel::ClearWaves,
            Panel::Bitrate,
            Panel::CellularBitrate,
            Panel::Format,
            Panel::CellularFormat,
            Panel::ReplayGain,
            #[cfg(target_os = "macos")]
            Panel::Equalizer,
        ] {
            let output = ctx.run(Default::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(265.);
                    app.playback_panel(ui, panel);
                });
            });
            assert!(!output.shapes.is_empty());
        }
    }
}
