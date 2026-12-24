use super::appearance::option;
use super::settings::{info, section_title, settings_link};
use super::*;
use crate::{
    release::{REPOSITORY, VERSION},
    updates::{Install, InstallError, Problem},
};
use std::sync::atomic::Ordering;

impl Rustio {
    pub(super) fn update_settings(&mut self, ui: &mut Ui) -> bool {
        section_title(ui, self.t("settings.updatesSettings.currentVersionLabel"));
        info(
            ui,
            &format!("Rustio {VERSION} · GitHub Releases\n{REPOSITORY}"),
        );
        let daily_check = match self.prefs.language.as_str() {
            "de" => "Einmal täglich, solange Rustio geöffnet ist",
            "es" => "Una vez al día mientras Rustio esté abierto",
            "fr" => "Une fois par jour lorsque Rustio est ouvert",
            "it" => "Una volta al giorno quando Rustio è aperto",
            "pl" => "Raz dziennie, gdy Rustio jest otwarte",
            "pt-BR" => "Uma vez por dia enquanto o Rustio estiver aberto",
            "ru" => "Раз в сутки, пока Rustio открыт",
            "zh-CN" => "Rustio 打开时每天检查一次",
            _ => "Once a day while Rustio is open",
        };
        let changed = option(
            ui,
            self.strings.t("settings.updatesSettings.autoCheckLabel"),
            daily_check,
            &mut self.prefs.updates.automatic,
        );
        if self.updates.checking {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(self.t("settings.updatesSettings.checking"));
            });
            return changed;
        }
        if !self.updates.install.busy()
            && settings_link(
                ui,
                "refresh-cw",
                self.t("settings.updatesSettings.checkNowLabel"),
                self.t("settings.updatesSettings.checkNowDescription"),
            )
        {
            self.check_updates(true);
        }
        match &self.updates.result {
            None => (),
            Some(Ok(None)) => info(ui, self.t("settings.updatesSettings.upToDate")),
            Some(Err(problem)) => info(ui, self.update_problem(problem)),
            Some(Ok(Some(release))) => {
                let title = self
                    .t("update.title")
                    .replace("{{version}}", &release.version);
                if settings_link(ui, "download", &title, self.t("update.viewFullRelease")) {
                    self.nav.open(Sheet::UpdateAvailable);
                }
            }
        }
        changed
    }

    pub(super) fn update_dialog(&mut self, ui: &mut Ui) {
        let Some(release) = self.updates.available() else {
            self.nav.sheet = None;
            return;
        };
        let title = self
            .t("update.title")
            .replace("{{version}}", &release.version);
        section_title(ui, &title);
        info(ui, &format!("GitHub Releases · {REPOSITORY}"));
        let mut open = None;
        let mut download = false;
        if let Some(asset) = &release.file {
            if asset.name.ends_with("-android.apk") {
                info(ui, &asset.name);
                match &self.updates.install {
                    Install::Downloading(progress) => {
                        let percent = progress.load(Ordering::Relaxed);
                        let status = self
                            .t("update.downloading")
                            .replace("{{percent}}", &percent.to_string());
                        ui.add(
                            ProgressBar::new(f32::from(percent) / 100.)
                                .fill(GREEN)
                                .text(status),
                        );
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                        if action(ui, "x", self.t("shared.cancel")) {
                            self.updates.install = Install::Idle;
                        }
                        return;
                    }
                    Install::Installing => {
                        ui.spinner();
                        info(ui, self.t("update.installing"));
                        return;
                    }
                    Install::Failed(error) => {
                        info(ui, self.install_problem(*error));
                        download = button(ui, self.t("update.retry"));
                    }
                    Install::Idle => download = button(ui, self.t("update.update")),
                }
            } else if asset.name.ends_with("-macos-arm64.zip") {
                info(
                    ui,
                    &format!("{} · {}", self.t("update.openBrowser"), asset.name),
                );
                if button(ui, self.t("update.update")) {
                    open = release.download_url();
                }
            }
        }
        if action(ui, "info", self.t("update.viewFullRelease")) {
            open = Some(release.details_url());
        }
        if action(ui, "x", self.t("update.later")) {
            self.nav.sheet = None;
        }
        if !release.notes.is_empty() {
            info(ui, &release.notes);
        }
        if download {
            self.download_update();
        } else if let Some(url) = open {
            self.nav.sheet = None;
            if !crate::platform::open_url(&url) {
                self.tell(self.t("update.errorDescription").to_owned());
            }
        }
    }

    fn install_problem(&self, error: InstallError) -> &str {
        let (permission, failed) = match self.prefs.language.as_str() {
            "de" => (
                "Erlaube Rustio in den Android-Einstellungen, Apps zu installieren.",
                "Das Android-Installationsprogramm konnte nicht geöffnet werden.",
            ),
            "es" => (
                "Permite que Rustio instale aplicaciones en los ajustes de Android.",
                "No se pudo abrir el instalador de Android.",
            ),
            "fr" => (
                "Autorisez Rustio à installer des applications dans les paramètres Android.",
                "Impossible d’ouvrir le programme d’installation Android.",
            ),
            "it" => (
                "Consenti a Rustio di installare app nelle impostazioni di Android.",
                "Impossibile aprire il programma di installazione di Android.",
            ),
            "pl" => (
                "Zezwól Rustio na instalowanie aplikacji w ustawieniach Androida.",
                "Nie udało się otworzyć instalatora Androida.",
            ),
            "pt-BR" => (
                "Permita que o Rustio instale apps nas configurações do Android.",
                "Não foi possível abrir o instalador do Android.",
            ),
            "ru" => (
                "Разрешите Rustio устанавливать приложения из этого источника в настройках Android.",
                "Не удалось установить обновление. Попробуйте ещё раз.",
            ),
            "zh-CN" => (
                "请在 Android 设置中允许 Rustio 安装应用。",
                "无法打开 Android 安装程序。",
            ),
            _ => (
                "Allow Rustio to install apps from this source in Android settings.",
                "Couldn’t open the Android installer.",
            ),
        };
        match error {
            InstallError::Download => self.t("update.errorDescription"),
            InstallError::Unverified => self.update_problem(&Problem::Unverified),
            InstallError::Permission => permission,
            InstallError::Installer => failed,
        }
    }

    fn update_problem(&self, problem: &Problem) -> &str {
        // The shared translations cover connectivity errors only. A 404 for
        // latest can also mean the repository has no public releases yet.
        let (missing, unverified) = match self.prefs.language.as_str() {
            "de" => (
                "Keine öffentliche Version auf GitHub gefunden.",
                "Das Update konnte nicht verifiziert werden.",
            ),
            "es" => (
                "No se encontraron versiones públicas en GitHub.",
                "No se pudo verificar la actualización.",
            ),
            "fr" => (
                "Aucune version publique trouvée sur GitHub.",
                "Impossible de vérifier l’authenticité de la mise à jour.",
            ),
            "it" => (
                "Nessuna versione pubblica trovata su GitHub.",
                "Impossibile verificare l’autenticità dell’aggiornamento.",
            ),
            "pl" => (
                "Nie znaleziono publicznego wydania w GitHub.",
                "Nie udało się potwierdzić autentyczności aktualizacji.",
            ),
            "pt-BR" => (
                "Nenhuma versão pública encontrada no GitHub.",
                "Não foi possível verificar a autenticidade da atualização.",
            ),
            "ru" => (
                "На GitHub не найдено публичных релизов.",
                "Не удалось подтвердить подлинность обновления.",
            ),
            "zh-CN" => ("GitHub 上没有找到公开发行版。", "无法验证更新的真实性。"),
            _ => (
                "No public release found on GitHub.",
                "The update could not be verified.",
            ),
        };
        match problem {
            Problem::Unreachable => self.t("settings.updatesSettings.checkFailed"),
            Problem::Missing => missing,
            Problem::Unverified => unverified,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        resources::{LANGUAGES, Strings},
        updates::Available,
    };

    #[test]
    fn release_dialog_renders_version_and_notes_in_all_languages() {
        let folder = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Rustio::new(ctx.clone(), folder.path().into(), "ru");
        app.updates.result = Some(Ok(Some(Available {
            tag: "v1.10.0".into(),
            version: "1.10.0".into(),
            notes: "Release notes".into(),
            file: Some(crate::release::Asset {
                name: "Rustio-1.10.0-android.apk".into(),
                size: 20,
                sha256: "a".repeat(64),
            }),
        })));
        for (locale, _) in LANGUAGES {
            app.prefs.language = locale.into();
            app.strings = Strings::new(locale);
            let render = |app: &mut Rustio| {
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 600.))),
                    ..Default::default()
                };
                let frame = ctx.run(input, |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(272.);
                        app.update_dialog(ui);
                    });
                });
                frame
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            app.updates.install = Install::Idle;
            let labels = render(&mut app);
            assert!(
                !labels
                    .iter()
                    .any(|label| label.contains(app.t("update.openBrowser")))
            );
            for expected in [
                app.t("update.title").replace("{{version}}", "1.10.0"),
                "Release notes".into(),
                "Rustio-1.10.0-android.apk".into(),
            ] {
                assert!(labels.contains(&expected), "{locale} {expected}");
            }
            app.updates.install =
                Install::Downloading(std::sync::Arc::new(std::sync::atomic::AtomicU8::new(37)));
            let labels = render(&mut app);
            assert!(
                labels.iter().any(|label| label.contains("37")),
                "{locale} {labels:?}"
            );
            assert!(
                labels.iter().any(|label| label == app.t("shared.cancel")),
                "{locale} {labels:?}"
            );
            app.updates.install = Install::Failed(InstallError::Permission);
            let labels = render(&mut app);
            assert!(
                labels
                    .iter()
                    .any(|label| label == app.install_problem(InstallError::Permission))
            );
            assert!(
                labels.iter().any(|label| label == app.t("update.retry")),
                "{locale} {labels:?}"
            );
        }
    }
}
