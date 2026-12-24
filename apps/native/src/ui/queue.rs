use super::*;
use crate::appearance::SwipeAction;

const TRACK_HEIGHT: f32 = 80.;
const EDIT_HEIGHT: f32 = 70.;

fn toolbar_action(ui: &mut Ui, symbol: &str, title: &str, tint: Color32, enabled: bool) -> bool {
    let w = ui
        .painter()
        .layout_no_wrap(title.into(), font(16., true), WHITE)
        .size()
        .x;
    let (r, response) = ui.allocate_exact_size(
        vec2(w + 25., 38.),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    icon(
        ui,
        r.left_center() + vec2(8., 0.),
        symbol,
        16.,
        if enabled { tint } else { MUTED },
    );
    label(ui, part(r, 24., 0.), title, 16., true, WHITE);
    ui.add_space(24.);
    response.clicked()
}

fn heading(ui: &mut Ui, text: &str) {
    ui.add_space(24.);
    let r = row(ui, 24.);
    label(ui, r, text, 16., true, SOFT);
}

fn slot_rect(area: Rect, slot: usize, height: f32) -> Rect {
    Rect::from_min_size(
        area.min + vec2(0., slot as f32 * height),
        vec2(area.width(), height),
    )
}

fn visible(ui: &Ui, area: Rect, count: usize, height: f32) -> std::ops::Range<usize> {
    let clip = ui.clip_rect();
    let first = ((clip.top() - area.top()) / height).floor() as usize;
    let last = ((clip.bottom() - area.top()) / height).ceil() as usize;
    first.min(count)..last.min(count)
}

fn grip(ui: &Ui, p: Pos2) {
    for x in [-2.5, 2.5] {
        for y in [-5., 0., 5.] {
            ui.painter().circle_filled(p + vec2(x, y), 1.4, MUTED);
        }
    }
}

#[derive(Clone)]
struct Removed {
    index: usize,
    track: Track,
    manual: bool,
    until: f64,
}

pub(super) fn swipe(ui: &Ui, r: Rect, id: Id, removable: bool, action: SwipeAction) -> (f32, bool) {
    if !removable && action == SwipeAction::Off {
        return (0., false);
    }
    let (pressed, down, released, pointer) = ui.input(|input| {
        (
            input.pointer.primary_pressed(),
            input.pointer.primary_down(),
            input.pointer.primary_released(),
            input.pointer.interact_pos(),
        )
    });
    let Some(pointer) = pointer else {
        return (0., false);
    };
    if pressed {
        if ui.rect_contains_pointer(part(r, 0., 72.)) {
            ui.data_mut(|d| d.insert_temp(id, pointer));
        } else {
            ui.data_mut(|d| d.remove::<Pos2>(id));
        }
    }
    let Some(origin) = ui.data(|d| d.get_temp::<Pos2>(id)) else {
        return (0., false);
    };
    let delta = pointer - origin;
    if !down || delta.y.abs() > 12. {
        ui.data_mut(|d| d.remove::<Pos2>(id));
    }
    if delta.y.abs() > 12. || delta.x.abs() <= 15. || !(down || released) {
        return (0., false);
    }
    let dx = delta.x.clamp(
        if removable { -140. } else { 0. },
        if action == SwipeAction::Off { 0. } else { 140. },
    );
    if dx != 0. {
        let (panel, tint, name) = if dx < 0. {
            (
                r.with_min_x(r.right() + dx),
                Color32::from_rgb(235, 68, 68),
                "trash",
            )
        } else {
            (r.with_max_x(r.left() + dx), GREEN, action.icon())
        };
        ui.painter().rect_filled(panel, 6, tint);
        icon(ui, panel.center(), name, 24., INK);
    }
    (dx, released && dx.abs() >= 96.)
}

impl Rustio {
    pub(super) fn swipe_action(&self, t: &Track) -> SwipeAction {
        let a = self.prefs.appearance.swipe;
        if (t.spoken() || self.account.streams.contains_key(&t.id))
            && matches!(
                a,
                SwipeAction::Favorite | SwipeAction::Rate | SwipeAction::AddToPlaylist
            )
        {
            SwipeAction::Off
        } else {
            a
        }
    }

    pub(super) fn handle_swipe(&mut self, track: Track) {
        match self.swipe_action(&track) {
            SwipeAction::Off => {}
            SwipeAction::PlayNext => self.enqueue_track(track, true),
            SwipeAction::AddToQueue => self.enqueue_track(track, false),
            SwipeAction::Favorite => self.star(ItemKind::Track, track.id, track.starred),
            SwipeAction::Rate => self.nav.open(Sheet::Rating(track)),
            SwipeAction::ShowInfo => self.nav.open(Sheet::TrackInfo(track)),
            SwipeAction::AddToPlaylist => self.nav.open(Sheet::AddToPlaylist(track)),
        }
    }

    fn undo_id(&self, ui: &Ui) -> Id {
        ui.id()
            .with(("queue-undo", self.catalog.as_ref().map(|c| c.files.scope())))
    }

    pub(super) fn queue_page(&mut self, ui: &mut Ui) {
        self.queue_content(ui);
        let id = self.undo_id(ui);
        let Some(removed) = ui.data(|d| d.get_temp::<Removed>(id)) else {
            return;
        };
        if ui.input(|i| i.time) >= removed.until {
            ui.data_mut(|d| d.remove::<Removed>(id));
            return;
        }
        let clip = ui.clip_rect();
        let banner =
            Rect::from_center_size(clip.center_top() + vec2(0., 35.), vec2(clip.width(), 54.));
        ui.painter().rect_filled(banner, 8, CARD);
        let text = self
            .t("queue.removedTrackFromQueueMessage")
            .replace("{{title}}", &removed.track.title);
        let undo = self.t("queue.undo");
        let width = (ui
            .painter()
            .layout_no_wrap(undo.into(), font(15., true), WHITE)
            .size()
            .x
            + 24.)
            .min(banner.width() / 2.);
        let button = banner.with_min_x(banner.right() - width);
        label(ui, part(banner, 12., width), &text, 14., false, WHITE);
        center(ui, button, undo, 15., true, GREEN);
        if ui
            .interact(banner, id.with("undo-button"), Sense::click())
            .clicked()
        {
            ui.data_mut(|d| d.remove::<Removed>(id));
            self.account
                .queue
                .restore_upcoming(removed.index, removed.track, removed.manual);
            self.sync_player(true);
        }
    }

    fn queue_content(&mut self, ui: &mut Ui) {
        let count = self.account.queue.tracks().len();
        let next = self.account.queue.manual_lane().start;
        if count == 0 || self.nav.history {
            self.nav.editing = false;
        }
        let actions = row(ui, 40.);
        horizontal(ui, actions, "queue-actions", |ui| {
            if !self.nav.history {
                let (name, title, tint) = if self.nav.editing {
                    ("check", "queue.done", GREEN)
                } else {
                    ("list-ordered", "queue.order", WHITE)
                };
                if toolbar_action(ui, name, self.t(title), tint, count > 0) {
                    self.nav.editing = !self.nav.editing;
                }
            }
            if toolbar_action(
                ui,
                "list-plus",
                self.t("queue.createPlaylistAction"),
                WHITE,
                count > 0,
            ) {
                self.nav
                    .open(Sheet::NewPlaylist(self.account.queue.tracks().to_vec()));
            }
            let (clear, enabled) = if self.nav.history {
                ("queue.clearHistory", !self.account.history.is_empty())
            } else {
                ("queue.clear", next < count)
            };
            if toolbar_action(ui, "trash", self.t(clear), WHITE, enabled) {
                self.nav.open(Sheet::ClearQueue);
            }
            if toolbar_action(
                ui,
                "timer",
                self.t("queue.setTimer"),
                if self.timer.is_some() { GREEN } else { WHITE },
                true,
            ) {
                self.nav.open(Sheet::Timer);
            }
        });
        ui.add_space(12.);
        let tabs = row(ui, 40.);
        horizontal(ui, tabs, "queue-tabs", |ui| {
            for (history, key) in [(false, "queue.tabQueue"), (true, "queue.tabRecentlyPlayed")] {
                let selected = self.nav.history == history;
                let title = self.t(key);
                let width = ui
                    .painter()
                    .layout_no_wrap(title.into(), font(16., selected), WHITE)
                    .size()
                    .x
                    .ceil();
                let (r, response) = ui.allocate_exact_size(vec2(width, 40.), Sense::click());
                center(
                    ui,
                    r,
                    title,
                    16.,
                    selected,
                    if selected { WHITE } else { MUTED },
                );
                if selected {
                    ui.painter().rect_filled(
                        Rect::from_min_size(r.left_bottom() - vec2(0., 4.), vec2(width, 2.)),
                        1,
                        GREEN,
                    );
                } else if response.clicked() {
                    self.nav.history = history;
                    self.nav.editing = false;
                }
                ui.add_space(32.);
            }
        });

        let history = self.nav.history;
        if (history && self.account.history.is_empty()) || (!history && count == 0) {
            let r = row(ui, (ui.clip_rect().height() - 96.).max(60.));
            center(
                ui,
                r,
                self.t(if history {
                    "queue.recentlyPlayedEmpty"
                } else {
                    "queue.empty"
                }),
                16.,
                false,
                MUTED,
            );
            return;
        }
        if history {
            self.queue_rows(ui, 0..self.account.history.len(), true);
            return;
        }

        let lane = self.account.queue.manual_lane();
        let context = match self
            .account
            .queue
            .source
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            Some(name) => self.t("queue.nextFrom").replace("{{name}}", name),
            None => self.t("queue.nextUp").to_owned(),
        };
        if let Some(index) = self.account.queue.index() {
            heading(ui, self.t("queue.nowPlaying"));
            if self.nav.editing {
                let r = row(ui, EDIT_HEIGHT);
                self.edit_item(ui, r, index, true);
            } else if self.queue_rows(ui, index..index + 1, false) {
                return;
            }
        }
        if self.nav.editing {
            if next < count {
                heading(
                    ui,
                    if lane.is_empty() {
                        &context
                    } else {
                        self.t("queue.nextInQueue")
                    },
                );
                self.reorder_queue(ui, &context);
            }
        } else {
            if !lane.is_empty() {
                heading(ui, self.t("queue.nextInQueue"));
                if self.queue_rows(ui, lane.clone(), false) {
                    return;
                }
            }
            if lane.end < count {
                heading(ui, &context);
                self.queue_rows(ui, lane.end..count, false);
            }
        }
    }

    fn queue_rows(&mut self, ui: &mut Ui, range: std::ops::Range<usize>, history: bool) -> bool {
        let area = row(ui, range.len() as f32 * TRACK_HEIGHT);
        for slot in visible(ui, area, range.len(), TRACK_HEIGHT) {
            let i = range.start + slot;
            let r = slot_rect(area, slot, TRACK_HEIGHT);
            let track = if history {
                self.account.history[i].clone()
            } else {
                self.account.queue.tracks()[i].clone()
            };
            let playing = if history {
                self.account
                    .queue
                    .current()
                    .is_some_and(|t| t.id == track.id)
            } else {
                self.account.queue.index() == Some(i)
            };
            let swipe_id = ui.id().with(("queue-swipe", history, i, &track.id));
            let (dx, fired) = swipe(
                ui,
                r,
                swipe_id,
                !history && !playing,
                self.swipe_action(&track),
            );
            if fired {
                if dx < 0. {
                    let removed = Removed {
                        index: i,
                        track,
                        manual: self.account.queue.manual_lane().contains(&i),
                        until: ui.input(|i| i.time) + 5.,
                    };
                    self.account.queue.remove(i);
                    let undo = self.undo_id(ui);
                    ui.data_mut(|d| d.insert_temp(undo, removed));
                    self.sync_player(true);
                } else {
                    self.handle_swipe(track);
                }
                return true;
            }
            let r = r.translate(vec2(dx, 0.));
            let liked = self.starred(ItemKind::Track, &track.id, track.starred);
            let image = rect(r.left_center() + vec2(32., 0.), 64.);
            let menu = rect(r.right_center() - vec2(14., 0.), 40.);
            let info = part(r, 80., if liked { 74. } else { 36. });
            let press = ui.interact(
                part(r, 0., if liked { 74. } else { 34. }),
                ui.id().with(("queue-row", history, i)),
                Sense::click(),
            );
            if press.hovered() {
                ui.painter().rect_filled(r, 6, INK);
            }
            self.art(ui, image, track.cover.as_deref(), "music");
            label(
                ui,
                info.translate(vec2(0., -15.)),
                &track.title,
                18.,
                false,
                if playing { GREEN } else { WHITE },
            );
            label(
                ui,
                info.translate(vec2(0., 14.)),
                &track.artist,
                16.,
                false,
                MUTED,
            );
            if liked
                && icon_button(
                    ui,
                    menu.translate(vec2(-40., 0.)),
                    "heart-filled",
                    26.,
                    GREEN,
                )
            {
                self.star(ItemKind::Track, track.id.clone(), true);
            }
            if icon_button(ui, menu, "ellipsis-vertical", 26., SOFT) || press.secondary_clicked() {
                self.nav.open(Sheet::Track(track, (!history).then_some(i)));
                return true;
            }
            if press.clicked() {
                if history {
                    self.play(
                        self.account.history.clone(),
                        i,
                        Some(self.t("queue.tabRecentlyPlayed").into()),
                        Some(false),
                    );
                } else {
                    self.save_podcast_progress(false);
                    self.account.queue.select(i);
                    self.sync_player(false);
                }
                return true;
            }
        }
        false
    }

    fn edit_item(&mut self, ui: &mut Ui, r: Rect, index: usize, pinned: bool) -> bool {
        let track = self.account.queue.tracks()[index].clone();
        self.art(
            ui,
            rect(r.left_center() + vec2(68., 0.), 56.),
            track.cover.as_deref(),
            "music",
        );
        let text = part(r, 112., 32.);
        label(
            ui,
            text.translate(vec2(0., -12.)),
            &track.title,
            18.,
            false,
            if pinned { GREEN } else { WHITE },
        );
        label(
            ui,
            text.translate(vec2(0., 13.)),
            &track.artist,
            14.,
            false,
            MUTED,
        );
        if pinned {
            return false;
        }
        let p = r.left_center() + vec2(12., 0.);
        ui.painter().circle_stroke(p, 10., (2., MUTED));
        ui.painter()
            .line_segment([p - vec2(4., 0.), p + vec2(4., 0.)], (2., MUTED));
        hit(ui, rect(p, 40.)).clicked()
    }

    fn reorder_queue(&mut self, ui: &mut Ui, context: &str) {
        let lane = self.account.queue.manual_lane();
        let divider = (!lane.is_empty()).then_some(lane.len());
        let count = self.account.queue.tracks().len() - lane.start + usize::from(divider.is_some());
        let area = row(ui, count as f32 * EDIT_HEIGHT);
        let id = ui.id().with(("queue-grip", lane.start, count, divider));
        let dragging = ui.ctx().dragged_id();
        let stopped = ui.ctx().drag_stopped_id();
        let drag = dragging
            .or(stopped)
            .and_then(|active| (0..count).find(|i| id.with(i) == active));
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let destination =
            pointer.map(|p| (((p.y - area.top()) / EDIT_HEIGHT).floor() as usize).min(count - 1));
        if let (Some(from), Some(to)) = (drag, destination) {
            if stopped == Some(id.with(from)) {
                if from != to {
                    self.account.queue.move_upcoming(from, to);
                    self.sync_player(true);
                }
            } else {
                let target = slot_rect(area, to, EDIT_HEIGHT);
                ui.painter().rect_filled(target, 4, TINT);
                let clip = ui.clip_rect();
                if let Some(p) = pointer {
                    if p.y > clip.bottom() - 24. {
                        ui.scroll_with_delta(vec2(0., -8.));
                    }
                    if p.y < clip.top() + 24. {
                        ui.scroll_with_delta(vec2(0., 8.));
                    }
                }
            }
        }
        for slot in visible(ui, area, count, EDIT_HEIGHT) {
            let r = slot_rect(area, slot, EDIT_HEIGHT);
            let handle = r.right_center() - vec2(12., 0.);
            let response = ui
                .interact(rect(handle, 44.), id.with(slot), Sense::drag())
                .on_hover_cursor(CursorIcon::Grab);
            if response.dragged() {
                ui.painter().rect_filled(r, 6, CARD);
            }
            grip(ui, handle);
            if divider == Some(slot) {
                label(ui, part(r, 0., 32.), context, 16., true, SOFT);
            } else {
                let index = lane.start + slot - usize::from(divider.is_some_and(|d| slot > d));
                if self.edit_item(ui, r, index, false) {
                    self.account.queue.remove(index);
                    self.sync_player(true);
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(app: &mut Rustio, ctx: &Context, events: Vec<Event>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400., 800.))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ScrollArea::vertical().show(ui, |ui| app.queue_page(ui));
            });
        });
    }

    fn gesture(app: &mut Rustio, ctx: &Context, start: Pos2, end: Pos2) {
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        };
        frame(
            app,
            ctx,
            vec![Event::PointerMoved(start), press(start, true)],
        );
        if start != end {
            frame(app, ctx, vec![Event::PointerMoved(end)]);
        }
        frame(app, ctx, vec![press(end, false)]);
    }

    fn setup() -> (Rustio, Context) {
        let root = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Rustio::new(ctx.clone(), root.path().into(), "ru");
        let tracks = ["A", "B", "C", "D"]
            .into_iter()
            .map(|name| Track {
                id: name.into(),
                title: name.into(),
                ..Default::default()
            })
            .collect();
        app.account.queue.play(tracks, 0);
        frame(&mut app, &ctx, vec![]);
        (app, ctx)
    }

    #[test]
    fn drag_and_remove_upcoming_rows_keep_the_current_track() {
        let (mut app, ctx) = setup();
        let edit = pos2(45., 26.);
        let from = pos2(375., 302.);
        let to = pos2(375., 438.);
        let remove = pos2(20., 302.);
        for (start, end) in [(edit, edit), (from, to), (remove, remove)] {
            gesture(&mut app, &ctx, start, end);
        }
        let order: Vec<_> = app
            .account
            .queue
            .tracks()
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(order, ["A", "D", "B"]);
        assert_eq!(app.account.queue.current().unwrap().id, "A");
    }

    #[test]
    fn swipe_removal_and_undo_preserve_order() {
        let (mut app, ctx) = setup();
        gesture(&mut app, &ctx, pos2(250., 310.), pos2(100., 310.));
        assert_eq!(app.account.queue.peek_next().unwrap().id, "C");
        let undo = pos2(345., 40.);
        gesture(&mut app, &ctx, undo, undo);
        assert_eq!(app.account.queue.peek_next().unwrap().id, "B");
        gesture(&mut app, &ctx, pos2(100., 390.), pos2(210., 390.));
        assert_eq!(app.account.queue.peek_next().unwrap().id, "C");
        assert_eq!(app.account.queue.manual_lane(), 1..2);
    }
    #[test]
    fn right_swipe_uses_the_preference_without_removing_the_upcoming_song() {
        let (mut app, ctx) = setup();
        for action in [
            SwipeAction::Off,
            SwipeAction::ShowInfo,
            SwipeAction::Rate,
            SwipeAction::AddToPlaylist,
        ] {
            app.nav.sheet = None;
            app.prefs.appearance.swipe = action;
            gesture(&mut app, &ctx, pos2(100., 310.), pos2(230., 310.));
            match (action, &app.nav.sheet) {
                (SwipeAction::Off, None) => {}
                (SwipeAction::ShowInfo, Some(Sheet::TrackInfo(t)))
                | (SwipeAction::Rate, Some(Sheet::Rating(t)))
                | (SwipeAction::AddToPlaylist, Some(Sheet::AddToPlaylist(t))) => {
                    assert_eq!(t.id, "B")
                }
                _ => panic!("wrong action for {action:?}"),
            }
            assert_eq!(app.account.queue.tracks().len(), 4);
        }
    }
}
