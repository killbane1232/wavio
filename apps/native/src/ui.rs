mod appearance;
mod bookmarks;
mod browse;
mod collection;
mod folders;
mod login;
mod media;
mod migration;
mod offline;
mod playback_settings;
mod player;
mod playlists;
mod queue;
mod settings;
mod sheets;
mod track_actions;
mod tracks;
mod updates;
mod widgets;

use crate::app::{Page, Rustio, Sheet};
use crate::backend::{AlbumOrder, ItemKind, Track};
use crate::catalog::{Listing, Query};
use crate::storage::{Profile, Source};
use crate::worker::Group;
use egui::*;
use std::time::{Duration, Instant};
use widgets::*;

fn region(ui: &mut Ui, r: Rect, id: impl std::hash::Hash) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(r)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(r.intersect(ui.clip_rect()));
    child
}
fn horizontal(ui: &mut Ui, r: Rect, id: &str, draw: impl FnOnce(&mut Ui)) {
    let mut scroller = region(ui, r, id);
    ScrollArea::horizontal()
        .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut scroller, |ui| {
            ui.horizontal_centered(draw);
        });
}

impl Rustio {
    fn show_tab(&self, page: &Page) -> bool {
        match page {
            Page::Radio => self.prefs.appearance.radio,
            Page::Podcasts => self.prefs.appearance.podcasts,
            Page::Audiobooks => {
                self.prefs.appearance.audiobooks && self.login.profile.source == Source::Jellyfin
            }
            _ => true,
        }
    }

    fn output_picker(&mut self, ui: &mut Ui, r: Rect) {
        if icon_button(ui, r, "cast", 25., WHITE) && !crate::audio::select_output() {
            self.tell(self.t("player.outputNoDevices").to_owned());
        }
    }

    pub fn draw(&mut self, ctx: &Context) {
        if !self.show_tab(self.nav.page()) {
            self.nav.back();
        }
        let [left, top, right, bottom] = crate::audio::insets();
        CentralPanel::default()
            .frame(Frame::NONE.fill(if self.catalog.is_some() {
                Color32::BLACK
            } else {
                INK
            }))
            .show(ctx, |ui| {
                let bounds = ui.max_rect();
                let mut r = Rect::from_min_max(
                    bounds.min + vec2(left, top),
                    bounds.max - vec2(right, bottom),
                );
                if r.width() < 160. || r.height() < 90. {
                    return;
                }
                if r.width() > 820. {
                    r = Rect::from_center_size(r.center(), vec2(820., r.height()));
                }
                if self.catalog.is_none() {
                    self.login_screen(&mut region(ui, r, "login"));
                } else if matches!(self.nav.page(), Page::Player | Page::Lyrics)
                    && self.account.queue.current().is_some()
                {
                    self.player(ui, r);
                } else {
                    if matches!(self.nav.page(), Page::Player | Page::Lyrics) {
                        self.nav.back();
                    }
                    let page = self.nav.page().clone();
                    if matches!(
                        page,
                        Page::Home
                            | Page::Library
                            | Page::Search
                            | Page::Radio
                            | Page::Podcasts
                            | Page::Audiobooks
                            | Page::List(..)
                    ) {
                        let color = if let Page::List(_, _, cover) = &page {
                            self.cover(cover.as_deref())
                                .map_or(TINT, |(_, c)| c.gamma_multiply(0.65))
                        } else {
                            TINT
                        };
                        gradient(
                            ui,
                            Rect::from_min_size(bounds.min, vec2(bounds.width(), top + 320.)),
                            color,
                            Color32::BLACK,
                        );
                    }
                    let bar_height = if ctx.wants_keyboard_input() && bottom > 100. {
                        0.
                    } else {
                        60.
                    };
                    let mini = if self.account.queue.current().is_some() && bar_height > 0. {
                        66.
                    } else {
                        0.
                    };
                    let mut content = r;
                    content.max.y -= bar_height + mini;
                    if self.offline {
                        let banner = Rect::from_min_size(content.min, vec2(content.width(), 30.));
                        ui.painter().rect_filled(banner, 0, CARD);
                        center(
                            ui,
                            banner,
                            self.t("offlineBanner.serverUnreachable"),
                            13.,
                            true,
                            WHITE,
                        );
                        content.min.y += 30.;
                    }
                    if content.height() > 20. {
                        let mut area =
                            region(ui, part(content, 24., 24.), ("page", self.nav.tab, &page));
                        if let Page::List(key @ (Query::Tracks | Query::Downloads), ..) = &page {
                            self.all_tracks(&mut area, *key == Query::Downloads);
                        } else {
                            let album = matches!(page, Page::List(Query::Album(_), ..));
                            if !album {
                                self.header(&mut area, &page);
                            }
                            ScrollArea::vertical()
                                .id_salt("content")
                                .auto_shrink([false, false])
                                .scroll_bar_visibility(
                                    scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .show(&mut area, |ui| {
                                    ui.set_width(ui.available_width());
                                    match &page {
                                        Page::Home => self.home(ui),
                                        Page::Library | Page::LibrarySearch => {
                                            self.library_page(ui, page == Page::LibrarySearch)
                                        }
                                        Page::Folders(path) => self.folders(ui, path),
                                        Page::Search => self.search_page(ui),
                                        Page::Queue => self.queue_page(ui),
                                        Page::Bookmarks => self.bookmarks(ui),
                                        Page::List(key, title, cover) => {
                                            self.list_page(ui, key, title, cover.as_deref())
                                        }
                                        Page::Settings
                                        | Page::Servers
                                        | Page::Language
                                        | Page::Preferences(_) => self.settings(ui, &page),
                                        Page::Audiobooks => self.audiobooks(ui),
                                        Page::Radio | Page::Podcasts => {
                                            self.media(ui, page == Page::Podcasts)
                                        }
                                        Page::Player | Page::Lyrics => {}
                                    }
                                    ui.add_space(32.);
                                });
                            if album {
                                let back = rect(content.min + vec2(46., 38.), 40.);
                                ui.painter().circle_filled(
                                    back.center(),
                                    20.,
                                    Color32::from_black_alpha(110),
                                );
                                if icon_button(ui, back, "arrow-left", 24., WHITE) {
                                    self.nav.back();
                                }
                            }
                        }
                    }
                    if bar_height > 0. {
                        self.tabs(
                            ui,
                            Rect::from_min_size(
                                pos2(r.left(), r.bottom() - bar_height),
                                vec2(r.width(), bar_height),
                            ),
                        );
                        if mini > 0. {
                            self.mini(
                                ui,
                                Rect::from_min_size(
                                    pos2(r.left() + 8., content.bottom()),
                                    vec2(r.width() - 16., 64.),
                                ),
                            );
                        }
                    }
                }
                if let Some((text, _)) = &self.notice {
                    let width = (r.width() - 36.).min(480.);
                    let mut job =
                        text::LayoutJob::simple(text.clone(), font(14., true), WHITE, width - 24.);
                    job.halign = Align::Center;
                    job.wrap.max_rows = 6;
                    let galley = ui.painter().layout_job(job);
                    let height = (galley.size().y + 22.).max(52.);
                    let box_rect = Align2::CENTER_BOTTOM
                        .anchor_size(r.center_bottom() - vec2(0., 54.), vec2(width, height));
                    ui.painter()
                        .rect_filled(box_rect, 10, Color32::from_gray(60));
                    ui.painter().galley(
                        box_rect.center() - galley.rect.center().to_vec2(),
                        galley,
                        WHITE,
                    );
                }
                if let Some(sheet) = self.nav.sheet.clone() {
                    let id = match &sheet {
                        Sheet::Playback(panel) => Id::new(("playback", panel)),
                        Sheet::Appearance(panel) => {
                            Id::new(("appearance", std::mem::discriminant(panel)))
                        }
                        _ => Id::new(("sheet", std::mem::discriminant(&sheet))),
                    };
                    let area =
                        Modal::default_area(id).anchor(Align2::CENTER_BOTTOM, vec2(0., -bottom));
                    let response = Modal::new(id)
                        .area(area)
                        .backdrop_color(Color32::from_black_alpha(150))
                        .frame(
                            Frame::NONE
                                .fill(Color32::from_gray(31))
                                .inner_margin(20.)
                                .corner_radius(18),
                        )
                        .show(ctx, |ui| {
                            ui.set_width((r.width().min(540.) - 40.).max(100.));
                            let grip = row(ui, 16.);
                            ui.painter().rect_filled(
                                Rect::from_center_size(grip.center_top(), vec2(44., 4.)),
                                3,
                                MUTED,
                            );
                            // Anchored areas otherwise inherit the initial 400-point
                            // measurement. Allow long settings sheets to fill the
                            // viewport, while short menus shrink to their content.
                            let height = (r.height() * 0.8 - 56.).max(60.);
                            ScrollArea::vertical()
                                .min_scrolled_height(height)
                                .max_height(height)
                                .show(ui, |ui| self.sheet(ui, sheet));
                        });
                    if response.backdrop_response.clicked() {
                        self.nav.sheet = None;
                    }
                }
            });
    }

    fn header(&mut self, ui: &mut Ui, page: &Page) {
        ui.add_space(10.);
        let r = row(ui, 54.);
        let home = matches!(
            page,
            Page::Home | Page::Radio | Page::Podcasts | Page::Audiobooks
        );
        if home || matches!(page, Page::Search | Page::Library) {
            let avatar = rect(r.left_center() + vec2(20., 0.), 40.);
            ui.painter().circle(avatar.center(), 19., CARD, (2., GREEN));
            let name = self
                .login
                .profile
                .user
                .chars()
                .next()
                .unwrap_or('R')
                .to_uppercase()
                .to_string();
            center(ui, avatar, &name, 12., true, WHITE);
            if hit(ui, avatar).clicked() {
                self.nav.open(Sheet::Profile);
            }
            if home {
                self.output_picker(ui, rect(r.left_center() + vec2(70., 0.), 42.));
                horizontal(ui, part(r, 104., 0.), "modes", |ui| {
                    for (target, key) in [
                        (Page::Home, "home.tabs.music"),
                        (Page::Podcasts, "home.tabs.podcasts"),
                        (Page::Radio, "home.tabs.internetRadioStations"),
                        (Page::Audiobooks, "home.tabs.audiobooks"),
                    ] {
                        if !self.show_tab(&target) {
                            continue;
                        }
                        if chip(ui, self.t(key), *page == target) {
                            self.nav.tab = 0;
                            self.nav.stacks[0].truncate(1);
                            if target != Page::Home {
                                self.nav.push(target);
                            }
                        }
                    }
                });
            } else if *page == Page::Library {
                label(
                    ui,
                    part(r, 55., 83.),
                    self.t("library.title"),
                    (r.width() / 14.).min(30.),
                    true,
                    WHITE,
                );
                if icon_button(
                    ui,
                    rect(r.right_center() - vec2(62., 0.), 40.),
                    "search",
                    26.,
                    WHITE,
                ) {
                    self.nav.push(Page::LibrarySearch);
                }
                if icon_button(
                    ui,
                    rect(r.right_center() - vec2(16., 0.), 40.),
                    "plus",
                    26.,
                    WHITE,
                ) {
                    self.nav.open(Sheet::Create);
                }
            } else {
                label(
                    ui,
                    part(r, 55., 0.),
                    self.t("search.title"),
                    30.,
                    true,
                    WHITE,
                );
            }
        } else {
            if icon_button(
                ui,
                rect(r.left_center() + vec2(14., 0.), 44.),
                "arrow-left",
                26.,
                WHITE,
            ) {
                self.nav.back();
            }
            let settings_key;
            let title = match page {
                Page::Preferences(group) => {
                    settings_key = format!("settings.menu.{group}.title");
                    self.t(&settings_key)
                }
                Page::Settings => self.t("settings.title"),
                Page::LibrarySearch => self.t("library.searchPlaceholder"),
                Page::Folders(_) => self.t("shared.filters.folders"),
                Page::Servers => self.t("servers.title"),
                Page::Language => self.t("settings.displaySettings.languageLabel"),
                Page::Queue => self.t("queue.title"),
                Page::Bookmarks => self.t("player.bookmarks"),
                Page::List(_, title, _) => title,
                _ => "",
            };
            center(ui, part(r, 42., 42.), title, 20., true, WHITE);
            if let Page::List(key, _, _) = page
                && icon_button(
                    ui,
                    rect(r.right_center() - vec2(14., 0.), 42.),
                    "refresh-cw",
                    20.,
                    WHITE,
                )
            {
                self.invalidate(if matches!(key, Query::PlaylistFolder(_)) {
                    &Query::Playlists
                } else {
                    key
                });
            }
        }
        ui.add_space(14.);
    }

    fn tabs(&mut self, ui: &mut Ui, r: Rect) {
        let count = if self.prefs.create_tab { 4 } else { 3 };
        let w = r.width() / count as f32;
        for (i, (name, key)) in [
            ("house", "home"),
            ("search", "search"),
            ("library", "library"),
            ("plus", "create"),
        ]
        .into_iter()
        .take(count)
        .enumerate()
        {
            let slot = Rect::from_min_size(r.min + vec2(i as f32 * w, 0.), vec2(w, r.height()));
            let tint = if self.nav.tab == i {
                GREEN
            } else {
                Color32::from_gray(229)
            };
            icon(ui, slot.center_top() + vec2(0., 21.), name, 27., tint);
            center(
                ui,
                Rect::from_min_max(slot.min + vec2(2., 35.), slot.max - vec2(2., 0.)),
                self.t(&format!("shared.tabs.{key}")),
                12.,
                true,
                tint,
            );
            if hit(ui, slot).clicked() {
                if i == 3 {
                    self.nav.open(Sheet::Create);
                } else {
                    self.nav.tab(i);
                }
            }
        }
    }
}
