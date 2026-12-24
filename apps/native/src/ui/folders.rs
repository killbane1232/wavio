use super::*;
use crate::library::folders::FolderIndex;
use std::sync::{Arc, Weak};

#[derive(Clone)]
struct IndexState {
    source: Weak<Vec<Track>>,
    index: Option<Arc<FolderIndex>>,
}

#[derive(Clone)]
struct DirectTracks {
    source: Weak<Vec<Track>>,
    id: String,
    tracks: Arc<Vec<Track>>,
}

impl Rustio {
    fn folder_index(&self, tracks: &Arc<Vec<Track>>) -> Option<Arc<FolderIndex>> {
        let id = Id::new("folder-index");
        let source = Arc::downgrade(tracks);
        if let Some(state) = self.ctx.data(|d| d.get_temp::<IndexState>(id))
            && state.source.ptr_eq(&source)
        {
            return state.index;
        }
        let files = self.catalog.as_ref()?.files.clone();
        let tracks = tracks.clone();
        self.ctx.data_mut(|d| {
            d.insert_temp(
                id,
                IndexState {
                    source: source.clone(),
                    index: None,
                },
            )
        });
        self.jobs.run(
            Group::Browse,
            move || Arc::new(files.folder_index(&tracks)),
            move |app, index| {
                if app
                    .catalog
                    .as_ref()
                    .is_some_and(|c| source.ptr_eq(&Arc::downgrade(&c.tracks)))
                {
                    app.ctx.data_mut(|d| {
                        d.insert_temp(
                            id,
                            IndexState {
                                source,
                                index: Some(index),
                            },
                        )
                    });
                }
            },
        );
        None
    }

    pub(super) fn folders(&mut self, ui: &mut Ui, path: &str) {
        let Some(tracks) = self.catalog.as_ref().map(|c| c.tracks.clone()) else {
            return;
        };
        let Some(index) = self.folder_index(&tracks) else {
            let r = row(ui, 72.);
            ui.place(rect(r.center(), 30.), Spinner::new().color(GREEN));
            return;
        };
        let Some(folder) = index.lookup(path).filter(|f| f.count() > 0) else {
            self.message(ui, "shared.noData");
            return;
        };
        let name = if folder.name.is_empty() {
            self.t("shared.filters.folders")
        } else {
            &folder.name
        }
        .to_owned();
        if !folder.parent.is_empty() {
            let r = row(ui, 22.);
            label(ui, r, &folder.parent, 14., false, MUTED);
        }
        let r = row(ui, 62.);
        let info = part(r, 0., 96.);
        label(ui, info.translate(vec2(0., -11.)), &name, 19., true, WHITE);
        label(
            ui,
            info.translate(vec2(0., 13.)),
            &self.song_count(folder.count()),
            14.,
            false,
            MUTED,
        );
        if icon_button(
            ui,
            rect(r.right_center() - vec2(72., 0.), 42.),
            "shuffle",
            23.,
            GREEN,
        ) {
            self.play(
                folder.play_list(&tracks, true),
                0,
                Some(name.clone()),
                Some(true),
            );
        }
        let play = rect(r.right_center() - vec2(22., 0.), 42.);
        ui.painter().circle_filled(play.center(), 21., GREEN);
        if icon_button(ui, play, "play-filled", 19., WHITE) {
            self.play(
                folder.play_list(&tracks, false),
                0,
                Some(name.clone()),
                Some(false),
            );
        }
        ui.add_space(12.);
        let count = folder.children.len();
        if count > 0 {
            let area = row(ui, 64. * count as f32);
            let start = (((ui.clip_rect().top() - area.top()) / 64.).floor() as usize).min(count);
            let end = (((ui.clip_rect().bottom() - area.top()) / 64.).ceil() as usize).min(count);
            for (slot, &child) in folder.children.iter().enumerate().take(end).skip(start) {
                let child = &index.folders[child];
                let r = Rect::from_min_size(
                    area.min + vec2(0., slot as f32 * 64.),
                    vec2(area.width(), 64.),
                );
                let art = rect(r.left_center() + vec2(24., 0.), 48.);
                ui.painter().rect_filled(art, 6, CARD);
                icon(ui, art.center(), "folder", 24., WHITE);
                let text = part(r, 64., 28.);
                label(
                    ui,
                    text.translate(vec2(0., -10.)),
                    &child.name,
                    16.,
                    false,
                    WHITE,
                );
                label(
                    ui,
                    text.translate(vec2(0., 12.)),
                    &self.song_count(child.count()),
                    14.,
                    false,
                    MUTED,
                );
                icon(
                    ui,
                    r.right_center() - vec2(10., 0.),
                    "chevron-right",
                    20.,
                    SOFT,
                );
                if ui
                    .interact(r, ui.id().with(&child.id), Sense::click())
                    .clicked()
                {
                    self.nav.push(Page::Folders(child.id.clone()));
                    return;
                }
            }
        }
        let id = Id::new("folder-direct-tracks");
        let source = Arc::downgrade(&tracks);
        let direct = if let Some(old) = ui.data(|d| d.get_temp::<DirectTracks>(id))
            && old.source.ptr_eq(&source)
            && old.id == path
        {
            old.tracks
        } else {
            let direct = Arc::new(folder.direct(&tracks));
            ui.data_mut(|d| {
                d.insert_temp(
                    id,
                    DirectTracks {
                        source,
                        id: path.into(),
                        tracks: direct.clone(),
                    },
                )
            });
            direct
        };
        self.track_rows(ui, &direct, &name, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{catalog::Catalog, library::Library};

    #[test]
    fn rescanning_discards_late_folder_results() {
        let root = tempfile::tempdir().unwrap();
        let music = root.path().join("Music");
        std::fs::create_dir_all(music.join("A")).unwrap();
        std::fs::write(music.join("A/one.mp3"), []).unwrap();
        let files = Library::local(root.path(), &music);
        let old = Arc::new(files.scan().unwrap());
        let mut app = Rustio::new(Context::default(), root.path().to_owned(), "en");
        app.catalog = Some(Catalog {
            client: None,
            files,
            tracks: old.clone(),
            downloads: Arc::default(),
        });
        assert!(app.folder_index(&old).is_none());
        let fresh = Arc::new(Vec::new());
        app.catalog.as_mut().unwrap().tracks = fresh.clone();
        let stale = app.jobs.rx.recv_timeout(Duration::from_secs(3)).unwrap();
        stale(&mut app);
        assert!(app.folder_index(&fresh).is_none());
        let update = app.jobs.rx.recv_timeout(Duration::from_secs(3)).unwrap();
        update(&mut app);
        let index = app.folder_index(&fresh).unwrap();
        assert_eq!(index.lookup("").unwrap().count(), 0);
    }
}
