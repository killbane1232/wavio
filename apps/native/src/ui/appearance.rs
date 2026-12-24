use super::settings::{info, ordered_sections, section_title, settings_link};
use super::sheets::heading;
use super::*;
use crate::appearance::{Appearance, LayerKind, Panel, SEPARATORS, SwipeAction, TEXT_SIZES};
use crate::resources::{LANGUAGES, Strings};

pub(super) fn option(ui: &mut Ui, title: &str, description: &str, value: &mut bool) -> bool {
    let width = (ui.available_width() - 62.).max(40.);
    let title = ui
        .painter()
        .layout(title.into(), font(16., false), WHITE, width);
    let note = ui
        .painter()
        .layout(description.into(), font(14., false), MUTED, width);
    let r = row(ui, title.size().y + note.size().y + 28.);
    ui.painter()
        .galley(r.min + vec2(0., 18. + title.size().y), note, MUTED);
    ui.painter().galley(r.min + vec2(0., 12.), title, WHITE);
    let changed = hit(ui, r).clicked();
    if changed {
        *value = !*value;
    }
    let p = r.right_center() - vec2(22., 0.);
    ui.painter().rect_filled(
        Rect::from_center_size(p, vec2(43., 24.)),
        12,
        if *value { GREEN } else { CARD },
    );
    ui.painter()
        .circle_filled(p + vec2(if *value { 9. } else { -9. }, 0.), 9., WHITE);
    changed
}

pub(super) fn setting(ui: &mut Ui, strings: &Strings, key: &str, value: &mut bool) -> bool {
    option(
        ui,
        strings.t(&format!("settings.{key}Label")),
        strings.t(&format!("settings.{key}Description")),
        value,
    )
}

fn stepper(ui: &mut Ui, r: Rect, value: u8, min: u8, max: u8, step: u8, title: &str) -> Option<u8> {
    let p = r.center();
    for sign in [-1., 1.] {
        let c = p + vec2(sign * 38., 0.);
        let enabled = if sign < 0. { value > min } else { value < max };
        let color = if enabled { WHITE } else { MUTED };
        let clicked = hit(ui, rect(c, 34.)).clicked();
        ui.painter()
            .circle_filled(c, 16., Color32::from_white_alpha(20));
        center(
            ui,
            rect(c, 30.),
            if sign < 0. { "−" } else { "+" },
            20.,
            false,
            color,
        );
        if clicked && enabled {
            return Some(if sign < 0. {
                value.saturating_sub(step).max(min)
            } else {
                value.saturating_add(step).min(max)
            });
        }
    }
    center(
        ui,
        rect(p, 38.),
        title,
        if title == "Aa" {
            TEXT_SIZES[usize::from(value.min(4))].min(22.)
        } else {
            16.
        },
        true,
        WHITE,
    );
    None
}

fn order_buttons(ui: &mut Ui, r: Rect, index: usize, len: usize) -> Option<usize> {
    for (offset, symbol, target) in [
        (62., "arrow-up", index.checked_sub(1)),
        (20., "arrow-down", (index + 1 < len).then_some(index + 1)),
    ] {
        let pos = rect(r.right_center() - vec2(offset, 0.), 40.);
        if let Some(target) = target {
            if icon_button(ui, pos, symbol, 18., SOFT) {
                return Some(target);
            }
        } else {
            icon(ui, pos.center(), symbol, 18., MUTED.gamma_multiply(0.45));
        }
    }
    None
}

fn separator_example(separator: &str) -> String {
    format!("Rock{separator}80s")
}

impl Rustio {
    pub(super) fn appearance_settings(&mut self, ui: &mut Ui) -> bool {
        let language = LANGUAGES
            .iter()
            .find(|(tag, _)| *tag == self.prefs.language)
            .map_or("English", |(_, name)| *name);
        section_title(ui, self.t("settings.displaySettings.title"));
        if settings_link(
            ui,
            "languages",
            self.t("settings.displaySettings.languageLabel"),
            language,
        ) {
            self.nav.push(Page::Language);
        }
        let mut changed = setting(
            ui,
            &self.strings,
            "displaySettings.createTab",
            &mut self.prefs.create_tab,
        );
        let s = &self.strings;
        let p = &mut self.prefs.appearance;
        changed |= setting(
            ui,
            s,
            "displaySettings.showEmptyHomeSections",
            &mut p.show_empty,
        );
        if settings_link(
            ui,
            "house",
            s.t("settings.displaySettings.homeSectionsLabel"),
            s.t("settings.displaySettings.homeSectionsDescription"),
        ) {
            self.nav.open(Sheet::Appearance(Panel::Home));
        }
        changed |= setting(
            ui,
            s,
            "displaySettings.pinFavoritesShortcut",
            &mut p.pin_favorites,
        );
        changed |= setting(
            ui,
            s,
            "displaySettings.showShuffleLibraryShortcut",
            &mut p.shuffle_library,
        );
        let text = ui.painter().layout(
            s.t("settings.displaySettings.homeShortcutsCountLabel")
                .into(),
            font(16., false),
            WHITE,
            (ui.available_width() - 125.).max(60.),
        );
        let r = row(ui, (text.size().y + 8.).max(48.));
        ui.painter()
            .galley(r.left_center() - vec2(0., text.size().y * 0.5), text, WHITE);
        let count = p.shortcut_count() as u8;
        if let Some(next) = stepper(
            ui,
            rect(r.right_center() - vec2(56., 0.), 40.),
            count,
            2,
            20,
            2,
            &count.to_string(),
        ) {
            p.shortcuts = next;
            changed = true;
        }
        info(
            ui,
            s.t("settings.displaySettings.homeShortcutsCountDescription"),
        );
        if settings_link(
            ui,
            p.swipe.icon(),
            s.t("settings.displaySettings.swipeActionLabel"),
            s.t(&format!(
                "settings.displaySettings.swipeActionOptions.{}",
                p.swipe.key()
            )),
        ) {
            self.nav.open(Sheet::Appearance(Panel::Swipe));
        }
        let layers = p
            .layers(true, true)
            .map(|l| s.t(l.kind.key()))
            .collect::<Vec<_>>()
            .join(" · ");
        let enabled = self.prefs.player.source != "off";
        if ui
            .add_enabled_ui(enabled, |ui| {
                settings_link(
                    ui,
                    "captions",
                    s.t("settings.displaySettings.lyricsDisplayLabel"),
                    &layers,
                )
            })
            .inner
        {
            self.nav.open(Sheet::Appearance(Panel::Lyrics));
        }

        section_title(ui, s.t("settings.featureSettings.title"));
        let mut features = setting(ui, s, "featureSettings.podcasts", &mut p.podcasts);
        features |= setting(ui, s, "featureSettings.internetRadio", &mut p.radio);
        features |= setting(ui, s, "featureSettings.audiobooks", &mut p.audiobooks);
        if features {
            for stack in &mut self.nav.stacks {
                stack.retain(|page| match page {
                    Page::Podcasts
                    | Page::Preferences("podcasts")
                    | Page::List(Query::Podcasts | Query::Taddy(_) | Query::Episodes(..), ..) => {
                        p.podcasts
                    }
                    Page::Radio
                    | Page::Preferences("radio")
                    | Page::List(Query::Stations | Query::TopRadio | Query::Radio(_), ..) => {
                        p.radio
                    }
                    Page::Audiobooks | Page::List(Query::Audiobooks, ..) => p.audiobooks,
                    _ => true,
                });
            }
            changed = true;
        }
        section_title(ui, s.t("settings.libraryDisplaySettings.title"));
        let example = separator_example(&p.separator);
        changed |= option(
            ui,
            s.t("settings.libraryDisplaySettings.playlistFoldersLabel"),
            &s.t("settings.libraryDisplaySettings.playlistFoldersDescription")
                .replace("{{example}}", &example),
            &mut p.detect_folders,
        );
        if p.detect_folders
            && settings_link(
                ui,
                "folder",
                s.t("settings.libraryDisplaySettings.separatorLabel"),
                &example,
            )
        {
            self.nav.open(Sheet::Appearance(Panel::Separator));
            self.nav.fields[0] = p.separator.clone();
        }
        section_title(ui, s.t("settings.hapticsSettings.title"));
        changed |= setting(ui, s, "hapticsSettings.enabled", &mut p.haptics);
        changed
    }

    pub(super) fn appearance_panel(&mut self, ui: &mut Ui, panel: Panel) {
        let s = &self.strings;
        let p = &mut self.prefs.appearance;
        let mut changed = false;
        match panel {
            Panel::Swipe => {
                heading(ui, s.t("settings.displaySettings.swipeActionLabel"));
                info(ui, s.t("settings.displaySettings.swipeActionDescription"));
                for a in SwipeAction::OPTIONS {
                    if action(
                        ui,
                        if p.swipe == a { "check" } else { a.icon() },
                        s.t(&format!(
                            "settings.displaySettings.swipeActionOptions.{}",
                            a.key()
                        )),
                    ) {
                        p.swipe = a;
                        changed = true;
                        self.nav.sheet = None;
                    }
                }
            }
            Panel::Separator => {
                heading(ui, s.t("settings.libraryDisplaySettings.separatorLabel"));
                info(
                    ui,
                    s.t("settings.libraryDisplaySettings.separatorDescription"),
                );
                for separator in SEPARATORS {
                    if action(
                        ui,
                        if p.separator == separator {
                            "check"
                        } else {
                            "folder"
                        },
                        &separator_example(separator),
                    ) {
                        p.separator = separator.into();
                        changed = true;
                        self.nav.sheet = None;
                    }
                }
                section_title(
                    ui,
                    s.t("settings.libraryDisplaySettings.separatorCustomLabel"),
                );
                let draft = &mut self.nav.fields[0];
                field(
                    ui,
                    draft,
                    s.t("settings.libraryDisplaySettings.separatorCustomPlaceholder"),
                    false,
                );
                if !draft.trim().is_empty() {
                    info(
                        ui,
                        &s.t("settings.libraryDisplaySettings.separatorPreview")
                            .replace("{{example}}", &separator_example(draft)),
                    );
                    if button(
                        ui,
                        s.t("settings.libraryDisplaySettings.separatorSaveAction"),
                    ) {
                        p.separator = draft.clone();
                        changed = true;
                        self.nav.sheet = None;
                    }
                }
            }
            Panel::Home => {
                heading(ui, s.t("settings.displaySettings.homeSectionsSheetTitle"));
                info(
                    ui,
                    s.t("settings.displaySettings.homeSectionsSheetDescription"),
                );
                let mut keys = ordered_sections(&self.prefs.order);
                let visible = keys
                    .iter()
                    .enumerate()
                    .filter(|(_, key)| super::browse::available(key, p))
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>();
                for (i, &pos) in visible.iter().enumerate() {
                    let key = keys[pos];
                    let r = row(ui, 54.);
                    let hidden = self.prefs.hidden.contains(key);
                    let name = part(r, 0., 84.);
                    icon(
                        ui,
                        name.left_center() + vec2(16., 0.),
                        if hidden { "eye-off" } else { "eye" },
                        20.,
                        if hidden { MUTED } else { GREEN },
                    );
                    label(
                        ui,
                        part(name, 37., 0.),
                        s.t(key),
                        16.,
                        false,
                        if hidden { MUTED } else { WHITE },
                    );
                    if hit(ui, name).clicked() {
                        changed = true;
                        if hidden {
                            self.prefs.hidden.remove(key);
                        } else {
                            self.prefs.hidden.insert(key.into());
                        }
                    }
                    if let Some(to) = order_buttons(ui, r, i, visible.len()) {
                        keys.swap(pos, visible[to]);
                        self.prefs.order = keys.iter().copied().map(str::to_owned).collect();
                        changed = true;
                    }
                }
                if !self.prefs.order.is_empty()
                    && action(
                        ui,
                        "refresh-cw",
                        s.t("settings.displaySettings.homeSectionsResetOrder"),
                    )
                {
                    self.prefs.order.clear();
                    changed = true;
                }
            }
            Panel::Lyrics => changed = lyrics_controls(ui, s, p),
        }
        if changed {
            self.save_prefs();
        }
    }
}

fn lyrics_controls(ui: &mut Ui, s: &Strings, p: &mut Appearance) -> bool {
    heading(ui, s.t("player.lyricsDisplay"));
    info(ui, s.t("player.lyricsDisplayDescription"));
    let mut changed = false;
    let pronunciation = p.layer_visible[LayerKind::Pronunciation as usize];
    let original = !pronunciation || p.layer_visible[LayerKind::Original as usize];
    for (i, kind) in p.order().into_iter().enumerate() {
        let k = kind as usize;
        let enabled = kind != LayerKind::Original || pronunciation;
        let shown = !enabled || p.layer_visible[k];
        let r = row(ui, 48.);
        let name = part(r, 0., 84.);
        icon(
            ui,
            name.left_center() + vec2(17., 0.),
            if shown { "eye" } else { "eye-off" },
            20.,
            if shown { GREEN } else { MUTED },
        );
        label(
            ui,
            part(name, 39., 0.),
            s.t(kind.key()),
            17.,
            false,
            if shown { WHITE } else { MUTED },
        );
        if enabled && hit(ui, name).clicked() {
            p.layer_visible[k] = !shown;
            changed = true;
        }
        if let Some(to) = order_buttons(ui, r, i, 3) {
            p.layer_order = p.order();
            p.layer_order.swap(i, to);
            changed = true;
        }
        let r = row(ui, 40.);
        if let Some(size) = stepper(
            ui,
            rect(r.left_center() + vec2(94., 0.), 40.),
            p.layer_sizes[k].min(4),
            0,
            4,
            1,
            "Aa",
        ) {
            p.layer_sizes[k] = size;
            changed = true;
        }
    }
    if pronunciation && !original {
        info(ui, s.t("player.lyricsOriginalFallback"));
    }
    if pronunciation && original {
        section_title(ui, s.t("player.lyricsSingAlong"));
        info(ui, s.t("player.lyricsSingAlongDescription"));
        for kind in [LayerKind::Original, LayerKind::Pronunciation] {
            if action(
                ui,
                if p.lead == kind { "check" } else { "captions" },
                s.t(kind.key()),
            ) {
                p.lead = kind;
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(app: &mut Rustio, events: Vec<Event>) -> FullOutput {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 3600.))),
            events,
            ..Default::default()
        };
        app.ctx.clone().run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                if let Some(sheet) = app.nav.sheet.clone() {
                    app.sheet(ui, sheet);
                } else {
                    app.settings(ui, &Page::Preferences("appearance"));
                }
            });
        })
    }

    fn click(app: &mut Rustio, key: &str) {
        let text = app.t(key).to_owned();
        let pos = render(app, vec![])
            .shapes
            .into_iter()
            .rev()
            .find_map(|s| {
                if let Shape::Text(label) = s.shape
                    && label.galley.text() == text
                {
                    Some(label.pos + vec2(6., 6.))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("no label {text}"));
        for pressed in [true, false] {
            render(
                app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ],
            );
        }
    }

    #[test]
    fn feature_switches_preserve_data_and_persist_across_restarts() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "ru");
        app.nav.push(Page::Podcasts);
        app.nav.push(Page::Preferences("appearance"));
        app.account.subscriptions.push(Default::default());
        click(&mut app, "settings.featureSettings.podcastsLabel");
        assert!(!app.prefs.appearance.podcasts);
        assert!(app.prefs.appearance.radio);
        assert!(!app.nav.stacks[0].contains(&Page::Podcasts));
        assert_eq!(app.account.subscriptions.len(), 1);
        click(&mut app, "settings.featureSettings.internetRadioLabel");
        assert!(!app.prefs.appearance.radio && app.prefs.radio);
        click(&mut app, "settings.featureSettings.audiobooksLabel");
        click(&mut app, "settings.hapticsSettings.enabledLabel");
        click(&mut app, "settings.displaySettings.swipeActionLabel");
        assert!(matches!(
            app.nav.sheet,
            Some(Sheet::Appearance(Panel::Swipe))
        ));
        click(
            &mut app,
            "settings.displaySettings.swipeActionOptions.showInfo",
        );
        let restored = Rustio::new(Context::default(), root.path().into(), "en");
        let p = &restored.prefs.appearance;
        assert!(!p.audiobooks && !p.radio && !p.podcasts && !p.haptics);
        assert_eq!(p.swipe, SwipeAction::ShowInfo);
    }

    #[test]
    fn panels_use_existing_translations_on_compact_screens() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "ru");
        app.prefs.appearance.detect_folders = true;
        app.prefs.appearance.layer_visible = [true; 3];
        for (locale, _) in LANGUAGES {
            app.strings = Strings::new(locale);
            app.prefs.language = locale.into();
            for panel in [Panel::Home, Panel::Separator, Panel::Swipe, Panel::Lyrics] {
                app.nav.open(Sheet::Appearance(panel));
                app.nav.fields[0] = " :: ".into();
                let result = render(&mut app, vec![]);
                assert!(
                    result
                        .shapes
                        .iter()
                        .any(|s| matches!(s.shape, Shape::Text(_))),
                    "{locale} {panel:?}"
                );
            }
            app.nav.open(Sheet::TrackInfo(Track {
                title: "A".into(),
                duration: 53,
                bitrate: 320,
                ..Default::default()
            }));
            render(&mut app, vec![]);
        }
    }
}
