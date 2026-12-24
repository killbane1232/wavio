use super::*;
use egui::epaint::QuadraticBezierShape;
use egui::scroll_area::ScrollBarVisibility;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SUBTLE: Color32 = Color32::from_gray(132);

fn waves(ui: &Ui) {
    let (screen, time) = ui.input(|i| (i.screen_rect(), i.time));
    let scale = screen.width() / 600.0;
    for (ratio, height, opacity, seconds, direction) in [
        (0.22, -80.0, 140, 18.0, -1.0),
        (0.42, 80.0, 89, 24.0, 1.0),
        (0.62, -60.0, 51, 30.0, -1.0),
    ] {
        let drift = (time * std::f64::consts::PI / seconds).cos() as f32 * direction * 36.0;
        let y = screen.top() + ratio * screen.height();
        let stroke = Stroke::new(
            2.0 * scale,
            Color32::from_rgba_unmultiplied(16, 185, 129, opacity),
        );
        for n in 0..4 {
            let x = screen.left() + (300.0 * (n as f32 - 1.0) + drift) * scale;
            let peak = if n % 2 == 0 { height } else { -height };
            ui.painter().add(QuadraticBezierShape::from_points_stroke(
                [
                    pos2(x, y),
                    pos2(x + 150.0 * scale, y + peak * scale),
                    pos2(x + 300.0 * scale, y),
                ],
                false,
                Color32::TRANSPARENT,
                stroke,
            ));
        }
    }
    ui.ctx().request_repaint_after(Duration::from_millis(50));
}

fn copy(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(Label::new(RichText::new(text).font(font(14., false)).color(color)).wrap());
}

fn link(ui: &mut Ui, title: &str) -> bool {
    let r = row(ui, 36.);
    let response = hit(ui, r);
    center(
        ui,
        r,
        title,
        14.,
        false,
        if response.hovered() { WHITE } else { SUBTLE },
    );
    response.clicked()
}

fn tile(ui: &mut Ui, r: Rect, image: &str, name: &str, selected: bool) -> bool {
    let response = hit(ui, r);
    ui.painter().rect_filled(
        r,
        6,
        if response.is_pointer_button_down_on() {
            TINT
        } else {
            CARD
        },
    );
    if selected {
        ui.painter()
            .rect_stroke(r, 6, (2., GREEN), StrokeKind::Inside);
    }
    let narrow = r.width() < 166.;
    let x = if narrow { 21. } else { 30. };
    icon(
        ui,
        r.left_center() + vec2(x, 0.),
        image,
        if narrow { 24. } else { 32. },
        WHITE,
    );
    let text = part(r, x * 2. - 2., 8.);
    let mut job = egui::text::LayoutJob::simple(
        name.into(),
        font(if narrow { 12. } else { 14. }, true),
        WHITE,
        text.width(),
    );
    job.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(
        text.left_center() - vec2(0., galley.size().y / 2.),
        galley,
        WHITE,
    );
    response.clicked()
}

pub(super) fn default_directory() -> String {
    if cfg!(target_os = "android") {
        "/storage/emulated/0/Music".into()
    } else {
        std::env::var("HOME")
            .map(|home| format!("{home}/Music"))
            .unwrap_or_default()
    }
}

fn server_address(protocol: &str, value: &str) -> String {
    let input = value.trim_start();
    let (scheme, address) = match input.split_once("://") {
        Some((scheme, host)) if scheme.eq_ignore_ascii_case("https") => ("https://", host),
        Some((scheme, host)) if scheme.eq_ignore_ascii_case("http") => ("http://", host),
        _ => (protocol, input),
    };
    let (host, path) = address.split_at(address.find(['/', '?', '#']).unwrap_or(address.len()));
    let authority = host.split_whitespace().collect::<String>();
    format!("{scheme}{authority}{path}")
}

fn host_field(ui: &mut Ui, address: &mut String, hint: &str) -> Response {
    if ui.available_width() < 180. {
        return field(ui, address, hint, false);
    }
    let protocol = if address.starts_with("http://") {
        "http://"
    } else {
        "https://"
    };
    let mut host = address.strip_prefix(protocol).unwrap_or(address).to_owned();
    let r = row(ui, 48.);
    ui.painter().rect_filled(r, 6, CARD);
    let toggle = r.with_max_x(r.left() + 108.);
    label(ui, part(toggle, 18., 23.), protocol, 16., false, WHITE);
    icon(
        ui,
        r.left_center() + vec2(95., 0.),
        "chevrons-up-down",
        14.,
        SOFT,
    );
    if hit(ui, toggle).clicked() {
        let next = if protocol == "http://" {
            "https://"
        } else {
            "http://"
        };
        *address = server_address(next, &host);
    }
    let response = input(ui, part(r, 114., 16.), &mut host, hint, false, false);
    if response.changed() {
        *address = server_address(protocol, &host);
    }
    if response.has_focus() {
        ui.painter()
            .rect_stroke(r, 6, (1.5, GREEN), StrokeKind::Inside);
    }
    response
}

fn enter(response: &Response) -> bool {
    response.lost_focus() && response.ctx.input(|i| i.key_pressed(Key::Enter))
}

#[derive(Clone)]
pub(super) struct Folders {
    pub(super) path: PathBuf,
    pub(super) children: Option<Result<Arc<Vec<String>>, String>>,
}

fn directories(path: &Path) -> Result<Arc<Vec<String>>, String> {
    let mut entries = std::fs::read_dir(path)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|item| item.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|item| item.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect::<Vec<_>>();
    entries.sort_by_cached_key(|name| name.to_lowercase());
    Ok(Arc::new(entries))
}

impl Rustio {
    pub(super) fn login_screen(&mut self, ui: &mut Ui) {
        waves(ui);
        ScrollArea::vertical()
            .id_salt("login")
            .auto_shrink([false, false])
            .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                let width = ui.available_width().min(480.) - 48.;
                ui.horizontal_top(|ui| {
                    ui.add_space((ui.available_width() - width) / 2.);
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.add_space(24.);
                        let logo = row(ui, 64.);
                        icon(ui, logo.center(), "logo", 64., WHITE);
                        ui.add_space(16.);
                        let heading = row(ui, 40.);
                        label(ui, heading, self.t("auth.login.title"), 30., true, WHITE);
                        ui.add_space(24.);
                        ui.add_enabled_ui(!self.login.busy, |ui| self.sign_in_form(ui));
                        ui.add_space(24.);
                    });
                });
            });
    }

    fn choose_source(&mut self, source: Source) {
        if self.login.profile.source == source {
            return;
        }
        let profile = &mut self.login.profile;
        if source == Source::Local {
            profile.address = default_directory();
            profile.user.clear();
        } else if profile.source == Source::Local
            || source == Source::WebDav
            || profile.source == Source::WebDav
        {
            profile.address = "https://".into();
            profile.user.clear();
        }
        profile.source = source;
        self.login.password.clear();
        self.login.error.clear();
        self.login.reveal = false;
        self.login.api_key = false;
        self.login.advanced = false;
        self.ctx
            .data_mut(|d| d.remove::<Folders>(Id::new("login.directories")));
    }

    fn source_picker(&mut self, ui: &mut Ui) {
        if !self.prefs.profiles.is_empty() {
            let r = row(ui, 48.);
            ui.painter().rect_filled(r, 6, CARD);
            let name = self
                .prefs
                .profiles
                .iter()
                .find(|p| **p == self.login.profile)
                .map(Profile::label)
                .unwrap_or_else(|| self.t("auth.login.serverPlaceholder").into());
            label(ui, part(r, 36., 56.), &name, 16., false, WHITE);
            icon(
                ui,
                r.right_center() - vec2(34., 0.),
                "chevron-down",
                20.,
                MUTED,
            );
            if hit(ui, r).clicked() {
                self.nav.open(Sheet::Servers);
            }
            let divider = row(ui, 56.);
            center(ui, divider, self.t("auth.login.choice"), 16., false, SUBTLE);
        }
        let library = matches!(self.login.profile.source, Source::Local | Source::WebDav);
        let grid = [
            [
                (
                    Source::Navidrome,
                    "navidrome",
                    "auth.login.serverTypeNavidrome",
                ),
                (
                    Source::OpenSubsonic,
                    "opensubsonic",
                    "auth.login.serverTypeOpenSubsonic",
                ),
            ],
            [
                (
                    Source::Jellyfin,
                    "jellyfin",
                    "auth.login.serverTypeJellyfin",
                ),
                (
                    if library {
                        self.login.profile.source.clone()
                    } else {
                        Source::Local
                    },
                    "library",
                    "auth.login.serverTypeLibrary",
                ),
            ],
        ];
        for pair in grid {
            let r = row(ui, 60.);
            let boxes = [
                r.with_max_x(r.center().x - 8.),
                r.with_min_x(r.center().x + 8.),
            ];
            for ((source, image, key), bounds) in pair.into_iter().zip(boxes) {
                if tile(
                    ui,
                    bounds,
                    image,
                    self.t(key),
                    self.login.profile.source == source,
                ) {
                    self.choose_source(source);
                }
            }
            ui.add_space(16.);
        }
        if matches!(self.login.profile.source, Source::Local | Source::WebDav) {
            let r = row(ui, 44.);
            ui.painter().rect_filled(r, 6, CARD);
            for (bounds, source, key) in [
                (
                    r.with_max_x(r.center().x),
                    Source::Local,
                    "auth.login.libraryTabLocal",
                ),
                (
                    r.with_min_x(r.center().x),
                    Source::WebDav,
                    "auth.login.serverTypeWebdav",
                ),
            ] {
                let active = self.login.profile.source == source;
                if active {
                    ui.painter().rect_filled(bounds, 6, GREEN);
                }
                center(
                    ui,
                    part(bounds, 6., 6.),
                    self.t(key),
                    14.,
                    true,
                    if active { INK } else { SOFT },
                );
                if hit(ui, bounds).clicked() {
                    self.choose_source(source);
                }
            }
            ui.add_space(16.);
        }
    }

    pub(super) fn list_directories(&mut self, id: Id, path: PathBuf) {
        self.ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Folders {
                    path: path.clone(),
                    children: None,
                },
            )
        });
        self.jobs.run(
            Group::Browse,
            move || {
                let children = directories(&path);
                (path, children)
            },
            move |app, (path, children)| {
                app.ctx.data_mut(|d| {
                    if d.get_temp::<Folders>(id)
                        .is_some_and(|open| open.path == path)
                    {
                        d.insert_temp(
                            id,
                            Folders {
                                path,
                                children: Some(children),
                            },
                        );
                    }
                });
            },
        );
    }

    fn local_path(&mut self, ui: &mut Ui) -> bool {
        let id = Id::new("login.directories");
        copy(ui, self.t("auth.login.localFoldersHelp"), MUTED);
        ui.add_space(8.);
        let Some(open) = self.ctx.data(|d| d.get_temp::<Folders>(id)) else {
            let pick = row(ui, 48.);
            ui.painter().rect_filled(pick, 6, CARD);
            ui.painter()
                .rect_stroke(pick, 6, (1., GREEN), StrokeKind::Inside);
            icon(ui, pick.left_center() + vec2(25., 0.), "folder", 20., GREEN);
            label(
                ui,
                part(pick, 44., 10.),
                self.t("auth.login.localPickFolder"),
                15.,
                true,
                GREEN,
            );
            let clicked = hit(ui, pick).clicked();
            let pending = id.with("waiting-for-access");
            let waiting = ui.data(|d| d.get_temp::<bool>(pending).unwrap_or_default());
            if clicked || waiting {
                let access = crate::audio::local_access(clicked);
                ui.data_mut(|d| d.insert_temp(pending, access.is_none()));
                if access == Some(false) {
                    self.login.error = self.t("auth.login.localFoldersHelp").into();
                }
                if access == Some(true) {
                    self.login.error.clear();
                    let path = PathBuf::from(&self.login.profile.address);
                    self.list_directories(
                        id,
                        if path.is_absolute() {
                            path
                        } else {
                            default_directory().into()
                        },
                    );
                }
            }
            ui.add_space(8.);
            return enter(&field(
                ui,
                &mut self.login.profile.address,
                self.strings.t("auth.login.localFoldersLabel"),
                false,
            ));
        };
        let path = row(ui, 46.);
        label(
            ui,
            part(path, 42., 0.),
            &open.path.to_string_lossy(),
            14.,
            true,
            WHITE,
        );
        if let Some(parent) = open.path.parent()
            && icon_button(
                ui,
                rect(path.left_center() + vec2(17., 0.), 36.),
                "arrow-up",
                20.,
                WHITE,
            )
        {
            self.list_directories(id, parent.into());
        }
        match open.children.as_ref() {
            Some(Ok(list)) => {
                ScrollArea::vertical()
                    .id_salt(("folders", &open.path))
                    .max_height(220.)
                    .show_rows(ui, 54., list.len(), |ui, range| {
                        for index in range {
                            let name = &list[index];
                            if action(ui, "folder", name) {
                                self.list_directories(id, open.path.join(name));
                            }
                        }
                    });
                if button(ui, self.t("shared.done")) {
                    self.login.profile.address = open.path.to_string_lossy().into_owned();
                    self.login.error.clear();
                    self.ctx.data_mut(|d| d.remove::<Folders>(id));
                }
            }
            Some(Err(message)) => copy(ui, message, MUTED),
            None => {
                let r = row(ui, 44.);
                ui.place(rect(r.center(), 20.), Spinner::new().color(GREEN));
            }
        }
        if link(ui, self.t("shared.cancel")) {
            self.ctx.data_mut(|d| d.remove::<Folders>(id));
        }
        false
    }

    fn credentials(&mut self, ui: &mut Ui) -> bool {
        if self.login.profile.source == Source::Local {
            return self.local_path(ui);
        }
        let login = &mut self.login;
        let tr = &self.strings;
        let source = &login.profile.source;
        let api = matches!(source, Source::Navidrome | Source::OpenSubsonic);
        login.api_key &= api;
        let server = host_field(
            ui,
            &mut login.profile.address,
            tr.t("auth.login.urlPlaceholder"),
        );
        ui.add_space(16.);
        let mut focus_password = enter(&server);
        if !login.api_key {
            let user = field(
                ui,
                &mut login.profile.user,
                tr.t("auth.login.usernamePlaceholder"),
                false,
            );
            let advance = enter(&user);
            if focus_password {
                user.request_focus();
            }
            focus_password = advance;
        } else {
            copy(
                ui,
                tr.t(if source == &Source::Navidrome {
                    "auth.login.apiKeyNavidromeHowTo"
                } else {
                    "auth.login.apiKeyOpenSubsonicHowTo"
                }),
                SOFT,
            );
        }
        ui.add_space(16.);
        let r = row(ui, 48.);
        ui.painter().rect_filled(r, 6, CARD);
        let hint = tr.t(if login.api_key {
            "auth.login.apiKeyPlaceholder"
        } else {
            "auth.login.passwordPlaceholder"
        });
        let secret = input(
            ui,
            part(r, 28., 60.),
            &mut login.password,
            hint,
            !login.reveal,
            false,
        );
        if focus_password {
            secret.request_focus();
        }
        if secret.has_focus() {
            ui.painter()
                .rect_stroke(r, 6, (1.5, GREEN), StrokeKind::Inside);
        }
        let eye = rect(r.right_center() - vec2(36., 0.), 42.);
        if icon_button(
            ui,
            eye,
            if login.reveal { "eye-off" } else { "eye" },
            22.,
            WHITE,
        ) {
            login.reveal = !login.reveal;
        }
        if source != &Source::WebDav {
            ui.add_space(6.);
            let r = row(ui, 40.);
            if hit(ui, r).clicked() {
                login.remember = !login.remember;
            }
            let box_rect = rect(r.left_center() + vec2(8., 0.), 16.);
            if login.remember {
                ui.painter().rect_filled(box_rect, 4, GREEN);
                icon(ui, box_rect.center(), "check", 14., INK);
            } else {
                ui.painter()
                    .rect_stroke(box_rect, 4, (1., SUBTLE), StrokeKind::Inside);
            }
            label(
                ui,
                part(r, 24., 0.),
                tr.t("auth.login.saveCredentials"),
                14.,
                false,
                SUBTLE,
            );
        }
        if api {
            let r = row(ui, 52.);
            if hit(ui, r).clicked() {
                login.advanced = !login.advanced;
            }
            label(
                ui,
                part(r, 0., 28.),
                tr.t("shared.advancedSettings"),
                14.,
                true,
                SUBTLE,
            );
            icon(
                ui,
                r.right_center() - vec2(11., 0.),
                if login.advanced {
                    "chevron-up"
                } else {
                    "chevron-down"
                },
                20.,
                SUBTLE,
            );
            if login.advanced {
                let r = row(ui, 42.);
                let key = if login.api_key {
                    "auth.login.apiKeyUsePassword"
                } else {
                    "auth.login.apiKeyUse"
                };
                label(ui, r, tr.t(key), 14., true, GREEN);
                if hit(ui, r).clicked() {
                    login.api_key = !login.api_key;
                    login.password.clear();
                    login.reveal = false;
                    login.error.clear();
                }
            }
        }
        enter(&secret)
    }

    fn sign_in_form(&mut self, ui: &mut Ui) {
        self.source_picker(ui);
        let submit = self.credentials(ui);
        if self.login.profile.source == Source::Local
            && self.ctx.data(|d| {
                d.get_temp::<Folders>(Id::new("login.directories"))
                    .is_some()
            })
        {
            return;
        }
        if !self.login.error.is_empty() {
            ui.add_space(8.);
            copy(ui, &self.login.error, Color32::from_rgb(252, 127, 127));
        }
        ui.add_space(16.);
        let r = part(row(ui, 54.), 16., 0.);
        let response = hit(ui, r);
        ui.painter().rect_filled(
            r,
            27,
            if response.is_pointer_button_down_on() {
                GREEN.gamma_multiply(0.7)
            } else {
                GREEN
            },
        );
        if self.login.busy {
            ui.place(rect(r.center(), 22.), Spinner::new().color(INK));
        } else {
            center(ui, r, self.t("auth.login.login"), 18., true, INK);
            if submit || response.clicked() {
                self.sign_in();
            }
        }
        ui.add_space(40.);
        match self.login.profile.source {
            Source::Navidrome => {
                if link(ui, self.t("auth.login.demo")) {
                    self.login.profile = Profile {
                        source: Source::Navidrome,
                        address: "https://demo.navidrome.org".into(),
                        user: "demo".into(),
                    };
                    self.login.password = "demo".into();
                    self.login.api_key = false;
                    self.login.reveal = false;
                    self.login.error.clear();
                    ui.scroll_to_rect(r, Some(Align::BOTTOM));
                }
                if link(ui, self.t("auth.login.navidromeSetupHelp")) {
                    ui.ctx().open_url(OpenUrl::new_tab(
                        "https://www.navidrome.org/docs/installation/",
                    ));
                }
            }
            Source::Jellyfin if link(ui, self.t("auth.login.jellyfinSetupHelp")) => {
                ui.ctx().open_url(OpenUrl::new_tab(
                    "https://jellyfin.org/docs/general/quick-start",
                ));
            }
            Source::Local => {
                if link(ui, self.t("auth.login.localSetupHelp")) {
                    self.login.advanced = !self.login.advanced;
                }
                if self.login.advanced {
                    copy(ui, self.t("auth.login.localInfoFormats"), SOFT);
                    ui.add_space(12.);
                    copy(ui, self.t("auth.login.localInfoMetadata"), SOFT);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(app: &mut Rustio, key: &str) {
        let label = app.t(key).to_owned();
        let context = app.ctx.clone();
        let mut render = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(446., 912.))),
                events,
                ..Default::default()
            };
            context.run(input, |ctx| {
                CentralPanel::default()
                    .frame(Frame::NONE)
                    .show(ctx, |ui| app.login_screen(ui));
            })
        };
        let output = render(Vec::new());
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() / 2.),
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing control {key}"));
        let events = [true, false].map(|pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        let _ = render(events.into());
    }

    #[test]
    fn demo_fills_without_connecting_and_library_tabs_clear_credentials() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().into(), "ru");
        click(&mut app, "auth.login.demo");
        assert_eq!(app.login.profile.address, "https://demo.navidrome.org");
        assert_eq!(app.login.profile.user, "demo");
        assert_eq!(app.login.password, "demo");
        assert!(!app.login.busy);
        click(&mut app, "auth.login.serverTypeLibrary");
        assert_eq!(app.login.profile.source, Source::Local);
        assert!(app.login.password.is_empty());
        assert!(app.login.profile.user.is_empty());
        click(&mut app, "auth.login.serverTypeWebdav");
        assert_eq!(app.login.profile.source, Source::WebDav);
        assert_eq!(app.login.profile.address, "https://");
    }

    #[test]
    fn picker_shows_subdirectories_only_in_case_insensitive_order() {
        let root = tempfile::tempdir().unwrap();
        for name in ["Zebra", "alpha", ".hidden"] {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        std::fs::write(root.path().join("notes.txt"), "test").unwrap();
        assert_eq!(
            directories(root.path()).unwrap().as_slice(),
            ["alpha", "Zebra"]
        );
    }

    #[test]
    fn address_keeps_directory_spaces_and_does_not_stack_schemes() {
        assert_eq!(
            server_address("https://", " nas .local :443/My Music"),
            "https://nas.local:443/My Music"
        );
        assert_eq!(
            server_address("https://", "http://localhost:4533"),
            "http://localhost:4533"
        );
    }
}
