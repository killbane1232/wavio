use super::*;
use crate::backend::Playlist;
use crate::storage::{LocalPlaylist, local_playlist_id};

fn text_block(ui: &mut Ui, message: &str, title: bool) {
    let (size, color) = if title { (20., WHITE) } else { (15., MUTED) };
    ui.add(egui::Label::new(RichText::new(message).font(font(size, title)).color(color)).wrap());
    ui.add_space(16.);
}

fn has_duplicates(app: &Rustio, target: &Playlist, track: &Track) -> bool {
    if app.client().is_none() {
        return app
            .account
            .playlists
            .iter()
            .any(|p| p.id == target.id && p.tracks.iter().any(|t| t.id == track.id));
    }
    app.pages
        .peek(&Query::Playlist(target.id.clone()))
        .is_some_and(|page| page.music.tracks.iter().any(|t| t.id == track.id))
}

impl Rustio {
    pub(super) fn playlist_form(&mut self, ui: &mut Ui, sheet: Sheet) {
        match sheet {
            Sheet::NewPlaylist(tracks) => {
                let from_queue = !tracks.is_empty() && *self.nav.page() == Page::Queue;
                text_block(
                    ui,
                    self.t(if from_queue {
                        "queue.createPlaylistTitle"
                    } else {
                        "newPlaylist.title"
                    }),
                    true,
                );
                let key = if from_queue {
                    "queue.createPlaylistNamePlaceholder"
                } else {
                    "newPlaylist.namePlaceholder"
                };
                let edit = field(ui, &mut self.nav.fields[0], self.strings.t(key), false);
                ui.add_space(20.);
                let submitted = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if button(ui, self.t("shared.create")) || submitted {
                    self.create_playlist(tracks, from_queue);
                }
            }
            Sheet::AddToPlaylist(track) => self.playlist_picker(ui, track),
            Sheet::DeletePlaylist(id) => {
                text_block(ui, self.t("playlists.deletePlaylistConfirmTitle"), true);
                if let Page::List(Query::Playlist(open_id), name, _) = self.nav.page()
                    && open_id == &id
                {
                    text_block(ui, name, false);
                }
                text_block(
                    ui,
                    self.t("playlists.deletePlaylistConfirmDescription"),
                    false,
                );
                if button(ui, self.t("shared.delete")) {
                    self.delete_playlist(id);
                }
                if action(ui, "x", self.t("shared.cancel")) {
                    self.nav.sheet = None;
                }
            }
            _ => {}
        }
    }

    fn create_playlist(&mut self, tracks: Vec<Track>, from_queue: bool) {
        let name = self.nav.fields[0].trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.nav.sheet = None;
        let done = move |app: &mut Rustio, result: Result<(), String>| {
            app.invalidate(&Query::Playlists);
            if app.account.offline.playlists {
                app.resync_downloads();
            }
            let key = match (from_queue, result.is_ok()) {
                (true, true) => "queue.createPlaylistSuccessMessage",
                (true, false) => "queue.createPlaylistErrorMessage",
                (false, true) => "newPlaylist.newPlaylistSuccessMessage",
                (false, false) => "newPlaylist.newPlaylistErrorMessage",
            };
            app.tell(app.t(key).to_owned());
        };
        if let Some(server) = self.client().cloned() {
            if tracks
                .iter()
                .any(|t| self.account.streams.contains_key(&t.id))
            {
                done(self, Err("External media".into()));
                return;
            }
            self.jobs.run(
                Group::Browse,
                move || {
                    let ids: Vec<_> = tracks.into_iter().map(|t| t.id).collect();
                    server.create_playlist(&name, &ids)
                },
                done,
            );
        } else {
            self.account.playlists.push(LocalPlaylist {
                id: local_playlist_id(),
                name,
                tracks,
            });
            self.persist();
            done(self, Ok(()));
        }
    }

    fn playlist_picker(&mut self, ui: &mut Ui, track: Track) {
        let Some(data) = self.listing(Query::Playlists) else {
            self.loading(ui, &Query::Playlists);
            return;
        };
        let selected: Vec<_> = data
            .playlists
            .iter()
            .filter(|p| self.nav.playlist_targets.contains(&p.id))
            .collect();
        if self.nav.confirm_duplicates {
            text_block(ui, self.t("playlists.duplicateTitle"), true);
            let duplicates: Vec<_> = selected
                .iter()
                .filter(|p| has_duplicates(self, p, &track))
                .map(|p| p.name.as_str())
                .collect();
            text_block(
                ui,
                &self
                    .t("playlists.duplicateDescription_one")
                    .replace("{{playlists}}", &duplicates.join(", ")),
                false,
            );
            if button(ui, self.t("playlists.addAnyway")) {
                self.add_to_playlists(&selected, track);
            } else if action(ui, "x", self.t("shared.cancel")) {
                self.nav.confirm_duplicates = false;
            }
            return;
        }
        text_block(ui, self.t("playlists.addToPlaylistTitle"), true);
        field(
            ui,
            &mut self.nav.fields[0],
            self.strings.t("playlists.searchPlaylistsPlaceholder"),
            false,
        );
        if action(ui, "plus", self.t("playlists.newPlaylist")) {
            self.nav.open(Sheet::NewPlaylist(vec![track]));
            return;
        }
        let search = self.nav.fields[0].trim().to_lowercase();
        let candidates = data
            .playlists
            .iter()
            .filter(|p| p.name.to_lowercase().contains(&search));
        let height = (ui.ctx().screen_rect().height() * 0.32).clamp(110., 300.);
        ui.add_space(6.);
        ScrollArea::vertical()
            .id_salt("playlist-options")
            .max_height(height)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                for p in candidates {
                    let area = row(ui, 80.);
                    if !ui.is_rect_visible(area) {
                        continue;
                    }
                    let checked = self.nav.playlist_targets.contains(&p.id);
                    self.art(
                        ui,
                        rect(area.left_center() + vec2(32., 0.), 64.),
                        p.cover.as_deref(),
                        "list-music",
                    );
                    let title = part(area, 80., 38.);
                    label(
                        ui,
                        title.translate(vec2(0., -11.)),
                        &p.name,
                        16.,
                        false,
                        WHITE,
                    );
                    let subtitle = self
                        .t(if p.count == 1 {
                            "shared.songCount_one"
                        } else {
                            "shared.songCount_other"
                        })
                        .replace("{{count}}", &p.count.to_string());
                    label(
                        ui,
                        title.translate(vec2(0., 12.)),
                        &subtitle,
                        14.,
                        false,
                        MUTED,
                    );
                    let point = area.right_center() - vec2(16., 0.);
                    ui.painter().circle(
                        point,
                        11.,
                        if checked { GREEN } else { Color32::TRANSPARENT },
                        (2., if checked { GREEN } else { MUTED }),
                    );
                    if checked {
                        icon(ui, point, "check", 16., INK);
                    }
                    if ui
                        .interact(
                            area,
                            ui.make_persistent_id(("target", &p.id)),
                            Sense::click(),
                        )
                        .clicked()
                    {
                        if checked {
                            self.nav.playlist_targets.remove(&p.id);
                        } else {
                            self.nav.playlist_targets.insert(p.id.clone());
                            if self.client().is_some() {
                                self.listing(Query::Playlist(p.id.clone()));
                            }
                        }
                    }
                }
            });
        ui.add_space(16.);
        if selected
            .iter()
            .any(|p| self.pending.contains_key(&Query::Playlist(p.id.clone())))
        {
            let area = row(ui, 53.);
            ui.place(rect(area.center(), 26.), Spinner::new().color(GREEN));
        } else if button(ui, self.t("playlists.finished")) {
            if selected.is_empty() {
                self.nav.sheet = None;
            } else if selected.iter().any(|p| has_duplicates(self, p, &track)) {
                self.nav.confirm_duplicates = true;
            } else {
                self.add_to_playlists(&selected, track);
            }
        }
    }

    fn add_to_playlists(&mut self, selected: &[&Playlist], track: Track) {
        self.nav.sheet = None;
        let done = |app: &mut Rustio, outcomes: Vec<(String, String, bool)>| {
            let mut failed = Vec::new();
            let count = outcomes.len();
            for (id, name, ok) in outcomes {
                if ok {
                    app.invalidate(&Query::Playlist(id));
                } else {
                    failed.push(name);
                }
            }
            app.invalidate(&Query::Playlists);
            if app.account.offline.playlists {
                app.resync_downloads();
            }
            let message = if failed.is_empty() {
                app.t("playlists.addTrackSuccessMessage_one").to_owned()
            } else if failed.len() == count {
                app.t("playlists.addTrackErrorMessage_one").to_owned()
            } else {
                app.t("playlists.addTrackPartialErrorMessage_one")
                    .replace("{{playlists}}", &failed.join(", "))
            };
            app.tell(message);
        };
        if let Some(server) = self.client().cloned() {
            if self.account.streams.contains_key(&track.id) {
                self.tell(self.t("playlists.addTrackErrorMessage_one").to_owned());
                return;
            }
            if self.offline {
                let mut results = Vec::new();
                for p in selected {
                    if let Some(existing) = self.account.playlists.iter_mut().find(|t| t.id == p.id)
                    {
                        existing.tracks.push(track.clone());
                        self.stage_change(crate::offline::Change::Add(
                            p.id.clone(),
                            track.id.clone(),
                        ));
                        results.push((p.id.clone(), p.name.clone(), true));
                    } else {
                        results.push((p.id.clone(), p.name.clone(), false));
                    }
                }
                done(self, results);
                return;
            }
            let targets: Vec<_> = selected
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            self.jobs.run(
                Group::Browse,
                move || {
                    targets
                        .into_iter()
                        .map(|(id, name)| {
                            let ok = server
                                .add_to_playlist(&id, std::slice::from_ref(&track.id))
                                .is_ok();
                            (id, name, ok)
                        })
                        .collect()
                },
                done,
            );
        } else {
            let results = selected
                .iter()
                .map(|p| {
                    let mut target = self
                        .account
                        .playlists
                        .iter_mut()
                        .find(|local| local.id == p.id);
                    if let Some(local) = target.as_mut() {
                        local.tracks.push(track.clone());
                    }
                    (p.id.clone(), p.name.clone(), target.is_some())
                })
                .collect();
            self.persist();
            done(self, results);
        }
    }

    fn delete_playlist(&mut self, id: String) {
        self.nav.sheet = None;
        let target = id.clone();
        let done = move |app: &mut Rustio, result: Result<(), String>| {
            if result.is_err() {
                app.tell(app.t("playlists.deletePlaylistErrorMessage").to_owned());
                return;
            }
            let key = Query::Playlist(target);
            app.invalidate(&key);
            app.invalidate(&Query::Playlists);
            if app.account.offline.playlists {
                app.resync_downloads();
            }
            for stack in &mut app.nav.stacks {
                stack.retain(|page| !matches!(page,Page::List(q,_,_) if *q==key));
            }
            app.tell(app.t("playlists.deletePlaylistSuccessMessage").to_owned());
        };
        if let Some(server) = self.client().cloned().filter(|_| !self.offline) {
            self.jobs
                .run(Group::Browse, move || server.delete_playlist(&id), done);
        } else {
            self.account.playlists.retain(|p| p.id != id);
            if self.client().is_some() {
                self.stage_change(crate::offline::Change::Delete(id));
            } else {
                self.persist();
            }
            done(self, Ok(()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Account;
    use std::sync::Arc;

    fn song(id: &str) -> Track {
        Track {
            id: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn saving_queue_keeps_order_and_isolates_playlists_with_identical_names() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), folder.path().to_owned(), "en");
        let tracks = vec![song("a"), song("a"), song("b")];
        app.account.queue.play(tracks.clone(), 1);
        app.nav.fields[0] = "  ".into();
        app.create_playlist(Vec::new(), false);
        assert!(app.account.playlists.is_empty());
        app.nav.fields[0] = " Mix ".into();
        app.create_playlist(app.account.queue.tracks().to_vec(), true);
        app.create_playlist(Vec::new(), false);
        let first = app.account.playlists[0].id.clone();
        let second = app.account.playlists[1].id.clone();
        assert_ne!(first, second);
        assert_eq!(app.account.playlists[0].name, "Mix");
        assert_eq!(app.account.playlists[0].tracks, tracks);
        let saved = serde_json::to_string(&app.account).unwrap();
        app.account = serde_json::from_str::<Account>(&saved).unwrap();
        let targets = [
            Playlist {
                id: first.clone(),
                ..Default::default()
            },
            Playlist {
                id: second.clone(),
                ..Default::default()
            },
        ];
        assert!(has_duplicates(&app, &targets[0], &song("a")));
        assert!(!has_duplicates(&app, &targets[1], &song("a")));
        app.add_to_playlists(&[&targets[0], &targets[1]], song("c"));
        assert_eq!(app.account.playlists[0].tracks.len(), 4);
        assert_eq!(app.account.playlists[1].tracks[0].id, "c");
        let key = Query::Playlist(first.clone());
        app.pages.put(key.clone(), Arc::new(Listing::default()));
        app.nav.list(key.clone(), "Mix", None);
        app.nav.open(Sheet::DeletePlaylist(first.clone()));
        assert_eq!(app.account.playlists.len(), 2);
        app.delete_playlist(first);
        assert_eq!(app.account.playlists[0].id, second);
        assert_eq!(app.account.playlists.len(), 1);
        assert_eq!(app.account.queue.tracks(), tracks);
        assert_eq!(app.nav.page(), &Page::Home);
        assert!(!app.pages.contains(&key));
    }
}
