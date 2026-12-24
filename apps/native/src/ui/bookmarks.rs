use super::*;
use crate::backend::Bookmark;

enum Request {
    Refresh,
    Save(Bookmark),
    Remove(Bookmark),
}

#[derive(Clone, Copy)]
enum Sync {
    Busy(Instant),
    Idle,
}

impl Sync {
    fn busy(self) -> bool {
        matches!(self, Self::Busy(at) if at.elapsed() < Duration::from_secs(30))
    }
}

fn insert(marks: &mut Vec<Bookmark>, mark: Bookmark) -> bool {
    if marks.iter().any(|entry| entry.near(&mark))
        || marks
            .iter()
            .filter(|entry| entry.track.id == mark.track.id)
            .count()
            >= 50
    {
        return false;
    }
    let index = marks
        .iter()
        .position(|m| m.track.id == mark.track.id)
        .map_or(0, |first| {
            first
                + marks[first..]
                    .iter()
                    .take_while(|m| m.track.id == mark.track.id && m.position_ms < mark.position_ms)
                    .count()
        });
    marks.insert(index, mark);
    true
}

fn merge(marks: &mut Vec<Bookmark>, remote: Vec<Bookmark>) {
    marks.retain(|entry| !entry.remote);
    for mark in remote {
        if let Some(old) = marks.iter_mut().find(|m| m.near(&mark)) {
            *old = mark;
        } else {
            insert(marks, mark);
        }
    }
}

impl Rustio {
    fn bookmark_state(&self) -> Id {
        Id::new(("bookmarks", self.catalog.as_ref().map(|c| c.files.scope())))
    }

    fn bookmark_request(&mut self, request: Request) {
        let Some(client) = self.client().filter(|c| c.supports_bookmarks()).cloned() else {
            return;
        };
        let id = self.bookmark_state();
        if self.offline {
            return;
        }
        // A tap during refresh must not be lost or overwritten by the older listing.
        if let Some(Sync::Busy(at)) = self.ctx.data(|d| d.get_temp::<Sync>(id))
            && Sync::Busy(at).busy()
        {
            if let Request::Save(mark) = request {
                self.ctx.data_mut(|d| {
                    let pending = d.get_temp_mut_or_default::<Vec<Bookmark>>(id.with(at));
                    pending.retain(|entry| entry.track.id != mark.track.id);
                    pending.push(mark);
                });
            }
            return;
        }
        let at = Instant::now();
        self.ctx.data_mut(|d| d.insert_temp(id, Sync::Busy(at)));
        self.jobs.run(
            Group::Browse,
            move || {
                let result = match &request {
                    Request::Refresh => client.bookmarks(),
                    Request::Save(mark) => client.create_bookmark(mark).map(|_| vec![]),
                    Request::Remove(mark) => client.delete_bookmark(&mark.track.id).map(|_| vec![]),
                };
                (request, result)
            },
            move |app, (request, result)| {
                let pending = app.ctx.data_mut(|d| {
                    d.insert_temp(id, Sync::Idle);
                    d.remove_temp::<Vec<Bookmark>>(id.with(at))
                        .unwrap_or_default()
                });
                let remote = match result {
                    Ok(marks) => marks,
                    Err(error) => {
                        app.tell(error);
                        return;
                    }
                };
                let marks = &mut app.account.bookmarks;
                match request {
                    Request::Refresh => merge(marks, remote),
                    Request::Save(new) => {
                        // Subsonic has one slot per track. Preserve earlier positions locally.
                        for mark in marks.iter_mut().filter(|m| m.track.id == new.track.id) {
                            mark.remote = mark.position_ms == new.position_ms;
                        }
                    }
                    Request::Remove(old) => {
                        marks.retain(|m| m != &old);
                        app.tell(app.t("player.bookmarkRemoved").to_owned());
                    }
                }
                app.persist();
                for mark in pending {
                    if app.account.bookmarks.contains(&mark) {
                        app.bookmark_request(Request::Save(mark));
                    }
                }
            },
        );
    }

    pub(super) fn bookmark_current(&mut self) {
        let Some(track) = self.account.queue.current().cloned() else {
            return;
        };
        let seconds = self.status.position.max(0.).round() as u64;
        let Some(mark) = Bookmark::new(track, seconds.saturating_mul(1000)) else {
            return;
        };
        if !insert(&mut self.account.bookmarks, mark.clone()) {
            return;
        }
        self.persist();
        self.tell(self.t("player.bookmarkAdded").to_owned());
        if !self.account.streams.contains_key(&mark.track.id) {
            self.bookmark_request(Request::Save(mark));
        }
    }

    fn remove_bookmark(&mut self, mark: Bookmark) {
        if mark.remote {
            if self.offline {
                self.tell(self.t("offlineBanner.serverUnreachable").to_owned());
            } else {
                self.bookmark_request(Request::Remove(mark));
            }
        } else {
            self.account.bookmarks.retain(|m| m != &mark);
            self.persist();
            self.tell(self.t("player.bookmarkRemoved").to_owned());
        }
    }

    fn play_bookmark(&mut self, mark: Bookmark) {
        if self.offline && !self.downloaded(&mark.track) {
            self.tell(self.t("offlineBanner.serverUnreachable").to_owned());
            return;
        }
        let seconds = mark.seconds();
        if self.loaded
            && self
                .account
                .queue
                .current()
                .is_some_and(|t| t.id == mark.track.id)
        {
            self.seek_bookmark(seconds);
        } else {
            self.play_at(vec![mark.track], 0, Some("bookmarks".into()), seconds);
        }
    }

    pub(super) fn bookmarks(&mut self, ui: &mut Ui) {
        let remote = !self.offline && self.client().is_some_and(|c| c.supports_bookmarks());
        let id = self.bookmark_state();
        let state = ui.data(|d| d.get_temp::<Sync>(id));
        let busy = remote && state.is_some_and(Sync::busy);
        let header = row(ui, 58.);
        if remote {
            let refresh = rect(header.right_center() - vec2(20., 0.), 40.);
            if busy {
                ui.place(refresh, Spinner::new().color(GREEN));
            } else if icon_button(ui, refresh, "refresh-cw", 22., WHITE) || state.is_none() {
                self.bookmark_request(Request::Refresh);
            }
        }
        if self
            .account
            .queue
            .current()
            .is_some_and(|t| !t.id.starts_with("radio:"))
        {
            let save = part(header, 0., if remote { 46. } else { 0. });
            let text = self
                .t("player.setBookmarkAt")
                .replace("{{time}}", &clock(self.status.position.round() as u64));
            icon(
                ui,
                save.left_center() + vec2(15., 0.),
                "bookmark",
                23.,
                GREEN,
            );
            label(ui, part(save, 36., 0.), &text, 16., true, WHITE);
            if hit(ui, save).clicked() {
                self.bookmark_current();
            }
        }
        if self.account.bookmarks.is_empty() && (!remote || (!busy && state.is_some())) {
            self.message(ui, "shared.noData");
        }
        for i in 0..self.account.bookmarks.len() {
            let r = row(ui, 76.);
            if !ui.is_rect_visible(r) {
                continue;
            }
            let mark = self.account.bookmarks[i].clone();
            let track = &mark.track;
            self.art(
                ui,
                rect(r.left_center() + vec2(26., 0.), 52.),
                track.cover.as_deref(),
                "music",
            );
            let text = part(r, 64., 48.);
            label(
                ui,
                text.translate(vec2(0., -12.)),
                &track.title,
                17.,
                true,
                WHITE,
            );
            let detail = text.translate(vec2(0., 12.));
            let icon_name = if mark.remote { "server" } else { "hard-drive" };
            icon(
                ui,
                detail.left_center() + vec2(8., 0.),
                icon_name,
                15.,
                MUTED,
            );
            let mut caption = clock(mark.position_ms / 1000);
            if !track.artist.is_empty() {
                caption.push_str(" · ");
                caption.push_str(&track.artist);
            }
            label(ui, part(detail, 22., 0.), &caption, 14., false, MUTED);
            if !busy
                && icon_button(
                    ui,
                    rect(r.right_center() - vec2(20., 0.), 40.),
                    "trash",
                    21.,
                    MUTED,
                )
            {
                self.remove_bookmark(mark);
                break;
            }
            if hit(ui, part(r, 0., 44.)).clicked() {
                self.play_bookmark(mark);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker(id: &str, position: u64) -> Bookmark {
        Bookmark::new(
            Track {
                id: id.into(),
                ..Default::default()
            },
            position,
        )
        .unwrap()
    }

    #[test]
    fn markers_keep_local_positions_when_server_slot_changes() {
        let mut marks = vec![];
        assert!(insert(&mut marks, marker("song", 30_000)));
        assert!(!insert(&mut marks, marker("song", 31_000)));
        assert!(insert(&mut marks, marker("song", 12_000)));
        assert_eq!(marks[0].seconds(), 12.);
        let mut remote = marker("song", 20_500);
        remote.remote = true;
        merge(&mut marks, vec![remote.clone()]);
        merge(&mut marks, vec![remote]);
        assert_eq!(marks.len(), 3);
        assert_eq!(marks[1].seconds(), 20.5);
        merge(&mut marks, vec![]);
        assert_eq!(marks.len(), 2);
        for i in 1..=100 {
            insert(&mut marks, marker("song", i * 3000));
        }
        assert_eq!(marks.len(), 50);
    }

    #[test]
    fn bookmark_screen_saves_current_position_and_deletes_only_that_marker() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Context::default(), root.path().to_owned(), "ru");
        let files = crate::library::Library::local(root.path(), root.path());
        let path = crate::storage::account_path(root.path(), &files.scope());
        app.catalog = Some(crate::catalog::Catalog {
            files,
            client: None,
            tracks: Default::default(),
            downloads: Default::default(),
        });
        let mut track = marker("rss:123", 0).track;
        track.title = "Episode".into();
        track.cover = Some("taddy-cover:https://example.invalid/art".into());
        app.account.queue.play(vec![track], 0);
        app.status.position = 22.8;
        let tap = |app: &mut Rustio, pos: Pos2| {
            let ctx = app.ctx.clone();
            for events in [
                vec![],
                [true, false]
                    .map(|pressed| Event::PointerButton {
                        pos,
                        pressed,
                        button: PointerButton::Primary,
                        modifiers: Modifiers::NONE,
                    })
                    .to_vec(),
            ] {
                let _ = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360., 640.))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default()
                            .frame(Frame::NONE)
                            .show(ctx, |ui| app.bookmarks(ui));
                    },
                );
            }
        };
        tap(&mut app, pos2(110., 28.));
        app.jobs.flush_writes();
        let saved: crate::storage::Account = crate::storage::read(&path).unwrap();
        assert_eq!(saved.bookmarks[0].seconds(), 23.);
        assert!(
            !serde_json::to_string(&saved.bookmarks)
                .unwrap()
                .contains("://")
        );
        app.status.position = 53.;
        app.bookmark_current();
        tap(&mut app, pos2(340., 95.));
        assert_eq!(app.account.bookmarks.len(), 1);
        assert_eq!(app.account.bookmarks[0].seconds(), 53.);
    }
}
