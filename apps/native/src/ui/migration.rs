use super::settings::{info, section_title, settings_link};
use super::*;
use crate::migration::{Import, Phase};
use std::sync::{LazyLock, atomic::Ordering};

fn strings(language: &str) -> impl Fn(&str) -> &'static str + use<> {
    static DATA: LazyLock<serde_json::Value> = LazyLock::new(|| {
        serde_json::from_str(include_str!("../../assets/import.json")).expect("import translations")
    });
    let text = DATA.get(language).unwrap_or(&DATA["en"]);
    move |key| text[key].as_str().unwrap_or_default()
}

impl Rustio {
    #[cfg(not(target_os = "android"))]
    fn import_folder_picker(&mut self, ui: &mut Ui) {
        use super::login::{Folders, default_directory};
        let id = ui.id().with((
            "import-source",
            self.catalog.as_ref().map(|c| c.files.scope()),
        ));
        let Some(folder) = ui.data(|d| d.get_temp::<Folders>(id)) else {
            self.list_directories(id, default_directory().into());
            return;
        };
        info(ui, &folder.path.display().to_string());
        if let Some(parent) = folder.path.parent()
            && action(ui, "arrow-up", "..")
        {
            self.list_directories(id, parent.into());
            return;
        }
        match folder.children {
            Some(Ok(names)) => {
                ScrollArea::vertical()
                    .id_salt(id)
                    .max_height(240.)
                    .show_rows(ui, 54., names.len(), |ui, range| {
                        for i in range {
                            if action(ui, "folder", &names[i]) {
                                self.list_directories(id, folder.path.join(&names[i]));
                            }
                        }
                    });
                if button(ui, strings(&self.prefs.language)("choose")) {
                    self.scan_import(crate::migration::Folder(folder.path));
                    ui.data_mut(|d| d.remove::<Folders>(id));
                    return;
                }
            }
            Some(Err(error)) => info(ui, &error),
            None => {
                ui.spinner();
            }
        }
        if action(ui, "x", self.t("shared.cancel")) {
            self.migration = Import::default();
            ui.data_mut(|d| d.remove::<Folders>(id));
        }
    }

    pub(super) fn import_settings(&mut self, ui: &mut Ui) {
        let t = strings(&self.prefs.language);
        let mut copy = None;
        let mut restore = None;
        let dismiss = match &self.migration.phase {
            Phase::Idle => {
                if settings_link(ui, "folder", t("title"), t("hint")) {
                    self.migration.phase = Phase::Picking;
                    #[cfg(target_os = "android")]
                    if !crate::import_android::choose() {
                        self.migration.phase = Phase::Failed;
                    }
                }
                if self.client().is_some()
                    && settings_link(ui, "download", t("backup"), t("backupHint"))
                {
                    self.migration.phase = Phase::Picking;
                    #[cfg(target_os = "android")]
                    if !crate::import_android::choose_backup() {
                        self.migration.phase = Phase::Failed;
                    }
                }
                return;
            }
            Phase::Picking => {
                #[cfg(not(target_os = "android"))]
                self.import_folder_picker(ui);
                #[cfg(target_os = "android")]
                {
                    ui.spinner();
                }
                return;
            }
            Phase::Scanning | Phase::Copying(_) => {
                let progress = &self.migration.progress;
                if let Phase::Copying(total) = self.migration.phase {
                    let done = progress.done.load(Ordering::Relaxed);
                    info(ui, &format!("{}  {done} / {total}", t("running")));
                    ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).fill(GREEN));
                    ui.add_space(8.);
                } else {
                    info(ui, t("scan"));
                    ui.spinner();
                }
                if !progress.cancel.load(Ordering::Relaxed)
                    && action(ui, "x", self.t("shared.cancel"))
                {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
                return;
            }
            Phase::Ready(plan) => {
                section_title(ui, t("title"));
                let can_restore = self.client().is_some() && !plan.restores.is_empty();
                if plan.warnings > 0 {
                    info(ui, t("metadata"));
                }
                if plan.batches.is_empty() && !can_restore {
                    info(ui, t("empty"));
                } else {
                    info(ui, &format!("{} · {}", t("to"), self.login.profile.label()));
                    if plan.batches.len() > 1 || plan.restores.len() > 1 {
                        info(ui, t("chooseAccount"));
                    }
                    for (i, batch) in plan.batches.iter().enumerate() {
                        let count = batch.count();
                        let mut detail = batch.label.clone();
                        if batch.bytes > 0 {
                            detail.push_str(&format!("  {:.1} MiB", batch.bytes as f64 / 1048576.));
                        }
                        if settings_link(
                            ui,
                            "folder",
                            &format!("{} · {count}", t("confirm")),
                            &detail,
                        ) {
                            copy = Some(i);
                        }
                    }
                    if can_restore {
                        info(ui, t("restoreHint"));
                        for (i, (scope, tracks)) in plan.restores.iter().enumerate() {
                            let mut detail = scope.clone();
                            for track in tracks.iter().filter(|t| !t.title.is_empty()).take(3) {
                                detail.push('\n');
                                if !track.artist.is_empty() {
                                    detail.extend(track.artist.chars().take(36));
                                    detail.push_str(" · ");
                                }
                                detail.extend(track.title.chars().take(48));
                            }
                            if settings_link(
                                ui,
                                "download",
                                &format!("{} · {}", t("restore"), tracks.len()),
                                &detail,
                            ) {
                                restore = Some(i);
                            }
                        }
                    }
                }
                action(ui, "x", self.t("shared.cancel"))
            }
            Phase::Finished(result) => {
                section_title(ui, t("title"));
                if result.full {
                    info(ui, t("full"));
                }
                if result.cancelled {
                    info(ui, t("cancelled"));
                }
                let (outcome, count) = if result.queued == 0 {
                    (t("added"), result.added)
                } else {
                    (t("queued"), result.queued)
                };
                info(
                    ui,
                    &format!(
                        "{} {} · {} {} · {} {}",
                        outcome,
                        count,
                        t("duplicate"),
                        result.skipped,
                        t("failed"),
                        result.failed
                    ),
                );
                if result.added > 0 && action(ui, "download", self.t("library.downloadedTracks")) {
                    self.nav.list(
                        Query::Downloads,
                        self.t("library.downloadedTracks").to_owned(),
                        None,
                    );
                }
                action(ui, "check", self.t("shared.done"))
            }
            Phase::Failed => {
                info(ui, t("readError"));
                action(ui, "x", self.t("shared.done"))
            }
        };
        if let Some(index) = copy {
            self.import_batch(index);
        } else if let Some(index) = restore {
            self.restore_backup(index);
        } else if dismiss {
            self.migration = Import::default();
        }
    }
}

#[cfg(test)]
#[test]
fn import_labels_cover_all_locales() {
    for (language, _) in crate::resources::LANGUAGES {
        for key in [
            "title",
            "hint",
            "choose",
            "scan",
            "empty",
            "confirm",
            "to",
            "duplicate",
            "added",
            "failed",
            "readError",
            "full",
            "cancelled",
            "running",
            "metadata",
            "chooseAccount",
            "backup",
            "backupHint",
            "restore",
            "restoreHint",
            "queued",
        ] {
            assert!(!strings(language)(key).is_empty(), "{language} {key}");
        }
    }
}
