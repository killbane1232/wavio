use super::*;

fn confirm(ui: &mut Ui, area: Rect, text: &str, primary: bool) -> bool {
    let tint = if primary { GREEN } else { WHITE };
    ui.painter().rect(
        area,
        24,
        if primary { GREEN } else { Color32::TRANSPARENT },
        (1., tint),
        StrokeKind::Inside,
    );
    center(
        ui,
        part(area, 10., 10.),
        text,
        17.,
        true,
        if primary { INK } else { WHITE },
    );
    hit(ui, area).clicked()
}

fn stars(ui: &mut Ui, value: u8) -> u8 {
    let area = row(ui, 68.);
    let width = area.width().min(210.);
    let band = Rect::from_center_size(area.center(), vec2(width, 44.));
    let response = ui.interact(
        band,
        ui.make_persistent_id("rating-stars"),
        Sense::click_and_drag(),
    );
    let mut selected = value;
    if let Some(position) = response.interact_pointer_pos() {
        let slot = (((position.x - band.left()) * 5. / width).floor() + 1.).clamp(0., 5.) as u8;
        if response.clicked() {
            selected = if slot == value { 0 } else { slot };
        } else if response.dragged()
            && response.drag_delta().x.abs() > response.drag_delta().y.abs()
        {
            selected = slot;
        }
    }
    for i in 0..5u8 {
        let point = band.left_center() + vec2((f32::from(i) + 0.5) * width / 5., 0.);
        let filled = i < selected;
        icon(
            ui,
            point,
            if filled { "star-filled" } else { "star" },
            26.,
            if filled { GREEN } else { MUTED },
        );
    }
    selected
}

impl Rustio {
    pub(super) fn track_action_form(&mut self, ui: &mut Ui, sheet: Sheet) {
        let rating = matches!(sheet, Sheet::Rating(_));
        let track = match &sheet {
            Sheet::Rating(track) | Sheet::RemoveFromPlaylist(track, _, _) => track,
            _ => return,
        };
        let title = row(ui, 42.);
        label(
            ui,
            part(title, 0., 40.),
            self.t(if rating {
                "tracks.rateModalTitle"
            } else {
                "tracks.removeFromPlaylist"
            }),
            20.,
            true,
            WHITE,
        );
        if icon_button(
            ui,
            rect(title.right_center() - vec2(16., 0.), 38.),
            "x",
            20.,
            WHITE,
        ) {
            self.nav.sheet = None;
            return;
        }
        let info = row(ui, 60.);
        self.art(
            ui,
            rect(info.left_center() + vec2(24., 0.), 48.),
            track.cover.as_deref(),
            "music",
        );
        let text = part(info, 62., 0.);
        label(
            ui,
            text.translate(vec2(0., -11.)),
            &track.title,
            16.,
            true,
            WHITE,
        );
        label(
            ui,
            text.translate(vec2(0., 11.)),
            &track.artist,
            14.,
            false,
            MUTED,
        );
        let mut selected = self
            .account
            .ratings
            .get(&track.id)
            .copied()
            .unwrap_or(track.rating);
        if rating {
            selected = stars(ui, self.nav.fields[0].parse().unwrap_or(selected));
            self.nav.fields[0] = selected.to_string();
        }
        ui.add_space(16.);
        let area = row(ui, 48.);
        let gap = area.width() / 2. + 6.;
        if confirm(ui, part(area, 0., gap), self.t("shared.cancel"), false) {
            self.nav.sheet = None;
        }
        if confirm(
            ui,
            part(area, gap, 0.),
            self.t(if rating {
                "shared.save"
            } else {
                "shared.offline.removeConfirmAction"
            }),
            true,
        ) {
            self.nav.sheet = None;
            match sheet {
                Sheet::Rating(track) => self.save_rating(track.id, selected),
                Sheet::RemoveFromPlaylist(track, id, index) => self.remove_entry(track, id, index),
                _ => {}
            }
        }
    }

    pub(super) fn save_rating(&mut self, id: String, value: u8) {
        let target = id.clone();
        let done = move |app: &mut Rustio, result: Result<(), String>| {
            if result.is_err() {
                app.tell(app.t("tracks.rateErrorMessage").to_owned());
                return;
            }
            app.account.ratings.insert(target, value);
            app.persist();
            app.tell(app.t("tracks.rateSuccessMessage").to_owned());
        };
        if let Some(client) = self
            .client()
            .filter(|_| !id.starts_with("rustio-import:"))
            .cloned()
        {
            if self.offline {
                self.stage_change(crate::offline::Change::Rate(id, value));
                done(self, Ok(()));
                return;
            }
            self.jobs
                .run(Group::Browse, move || client.rate(&id, value), done);
        } else {
            done(self, Ok(()));
        }
    }

    fn remove_entry(&mut self, track: Track, id: String, index: usize) {
        let target = id.clone();
        let done = move |app: &mut Rustio, result: Result<(), String>| {
            app.invalidate(&Query::Playlists);
            if app.account.offline.playlists {
                app.resync_downloads();
            }
            app.invalidate(&Query::Playlist(target));
            app.tell(
                app.t(if result.is_ok() {
                    "playlists.removeTrackSuccessMessage"
                } else {
                    "playlists.removeTrackErrorMessage"
                })
                .to_owned(),
            );
        };
        if let Some(client) = self.client().cloned().filter(|_| !self.offline) {
            self.jobs.run(
                Group::Browse,
                move || client.remove_from_playlist(&id, index, &track),
                done,
            );
        } else if let Some(playlist) = self.account.playlists.iter_mut().find(|p| p.id == id)
            && playlist
                .tracks
                .get(index)
                .is_some_and(|item| item.id == track.id)
        {
            playlist.tracks.remove(index);
            if self.client().is_some() {
                self.stage_change(crate::offline::Change::Remove(id, index, track.id));
            } else {
                self.persist();
            }
            done(self, Ok(()));
        } else {
            done(self, Err("Playlist has changed".into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::LocalPlaylist;

    fn frame(app: &mut Rustio, pointer: Option<(Pos2, bool)>) {
        let ctx = app.ctx.clone();
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(320., 480.))),
            ..Default::default()
        };
        if let Some((pos, pressed)) = pointer {
            input.events.push(Event::PointerMoved(pos));
            input.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            });
        }
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                if let Some(sheet) = app.nav.sheet.clone() {
                    app.track_action_form(ui, sheet);
                }
            });
        });
    }

    fn tap(app: &mut Rustio, pos: Pos2) {
        frame(app, Some((pos, true)));
        frame(app, Some((pos, false)));
    }

    #[test]
    fn rating_waits_for_save_and_tapping_the_same_star_clears_it() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), folder.path().to_owned(), "ru");
        let song = Track {
            id: "song".into(),
            rating: 2,
            ..Default::default()
        };
        app.nav.open(Sheet::Rating(song.clone()));
        frame(&mut app, None);
        assert_eq!(app.nav.fields[0], "2");
        tap(&mut app, pos2(202., 136.));
        assert_eq!(app.nav.fields[0], "4");
        assert!(app.account.ratings.is_empty());
        tap(&mut app, pos2(240., 210.));
        assert_eq!(app.account.ratings["song"], 4);
        app.nav.open(Sheet::Rating(song));
        frame(&mut app, None);
        tap(&mut app, pos2(202., 136.));
        tap(&mut app, pos2(240., 210.));
        assert_eq!(app.account.ratings["song"], 0);
    }

    #[test]
    fn local_removal_targets_one_occurrence_and_ignores_stale_indices() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), folder.path().to_owned(), "en");
        let song = Track {
            id: "song".into(),
            ..Default::default()
        };
        let other = Track {
            id: "other".into(),
            ..Default::default()
        };
        app.account.playlists.push(LocalPlaylist {
            id: "p".into(),
            name: "Mix".into(),
            tracks: vec![song.clone(), other.clone(), song.clone()],
        });
        app.nav
            .open(Sheet::RemoveFromPlaylist(song.clone(), "p".into(), 2));
        frame(&mut app, None);
        assert_eq!(app.account.playlists[0].tracks.len(), 3);
        tap(&mut app, pos2(240., 142.));
        assert_eq!(app.account.playlists[0].tracks.len(), 2);
        app.remove_entry(song.clone(), "p".into(), 1);
        assert_eq!(app.account.playlists[0].tracks, vec![song, other]);
    }
}
