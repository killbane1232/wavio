use super::*;
use crate::backend::ServerType;
use crate::sound::QueueSync;
use std::hash::{DefaultHasher, Hash, Hasher};

const PUSH_DELAY: Duration = Duration::from_secs(5);
const PROGRESS_INTERVAL: Duration = Duration::from_secs(30);

fn signature(account: &Account) -> u64 {
    let mut h = DefaultHasher::new();
    account.queue.index().hash(&mut h);
    for t in account.queue.tracks() {
        t.id.hash(&mut h);
    }
    h.finish()
}

fn eligible(account: &Account, track: &Track) -> bool {
    !track.spoken() && !account.streams.contains_key(&track.id) && !track.id.starts_with("radio:")
}

fn library_ids(account: &Account) -> Vec<String> {
    account
        .queue
        .tracks()
        .iter()
        .filter(|t| eligible(account, t))
        .map(|t| t.id.clone())
        .collect()
}

fn restore(account: &mut Account, tracks: Vec<Track>, index: usize, position_ms: u64) {
    // When the server's view is identical, preserve local podcast entries, shuffle
    // order, manual insertions and the album/playlist source.
    let indices: Vec<_> = account
        .queue
        .tracks()
        .iter()
        .enumerate()
        .filter_map(|(i, t)| eligible(account, t).then_some(i))
        .collect();
    if indices.len() == tracks.len()
        && indices
            .iter()
            .zip(&tracks)
            .all(|(&i, t)| account.queue.tracks()[i].id == t.id)
    {
        account.queue.select(indices[index]);
    } else {
        account.queue.play_from(tracks, index, None, Some(false));
    }
    account.queue_ledger.synced_ms = account.queue_ledger.changed_ms;
    account.queue_ledger.position_ms = position_ms;
}

impl Rustio {
    fn sync_policy(&self) -> &str {
        match (
            self.client().map(Client::kind),
            self.prefs.sound.queue_sync.as_str(),
        ) {
            (Some(ServerType::Navidrome | ServerType::OpenSubsonic), p @ ("server" | "local")) => p,
            _ => "off",
        }
    }

    pub(super) fn note_queue_edit(&mut self, position: f64, force: bool) {
        let enabled = self.sync_policy() != "off";
        let sync = &mut self.sound_state.sync;
        let sig = signature(&self.account);
        if !force && sync.signature == Some(sig) {
            return;
        }
        sync.signature = Some(sig);
        sync.resume = None;
        if !enabled {
            // A disabled sync must not retain an offset from another song.
            self.account.queue_ledger = Default::default();
            return;
        }
        self.account.queue_ledger.mark(position);
        sync.last_save = Some(Instant::now());
        sync.due = Some(Instant::now() + PUSH_DELAY);
    }

    pub(super) fn sync_tick(&mut self) {
        if self.sound_state.sync.policy != self.sync_policy() {
            let policy = self.sync_policy().to_owned();
            let position = self.account.queue_ledger.position_ms as f64 / 1000.;
            self.sound_state.sync = QueueSync {
                generation: self.sound_state.sync.generation.wrapping_add(1),
                signature: Some(signature(&self.account)),
                resume: (!self.loaded && position > 0. && policy != "off").then_some(position),
                policy,
                ..Default::default()
            };
        }
        let sync = &self.sound_state.sync;
        if sync.policy == "off" || sync.restoring || sync.sending {
            return;
        }
        if !sync.started {
            if self.offline {
                return;
            }
            let generation = sync.generation;
            let load = sync.policy == "server" && !self.loaded && !self.starting();
            self.sound_state.sync.started = true;
            if load {
                let client = self.client().unwrap().clone();
                let previous = signature(&self.account);
                let changed = self.account.queue_ledger.changed_ms;
                self.sound_state.sync.restoring = true;
                self.jobs.run(
                    Group::Browse,
                    move || client.play_queue(),
                    move |app, result| {
                        if app.sound_state.sync.generation != generation {
                            return;
                        }
                        app.sound_state.sync.restoring = false;
                        if let Ok(Some(remote)) = result
                            && app.sync_policy() == "server"
                            && !app.loaded
                            && !app.starting()
                            && changed == app.account.queue_ledger.changed_ms
                            && previous == signature(&app.account)
                            && !app.account.queue_ledger.prefer_local(remote.changed_ms)
                        {
                            restore(
                                &mut app.account,
                                remote.tracks,
                                remote.index,
                                remote.position_ms,
                            );
                            app.status.position = remote.position_ms as f64 / 1000.;
                            app.sound_state.sync.resume = Some(app.status.position);
                            app.sound_state.sync.signature = Some(signature(&app.account));
                            app.sound_state.sync.due = None;
                            app.persist();
                        } else if app.account.queue_ledger.pending() {
                            app.sound_state.sync.due = Some(Instant::now() + PUSH_DELAY);
                        }
                    },
                );
                return;
            }
            if self.account.queue.current().is_some() && self.sound_state.sync.due.is_none() {
                let position = self.sound_state.sync.resume.unwrap_or(self.status.position);
                self.account.queue_ledger.mark(position);
                self.sound_state.sync.due = Some(Instant::now() + PUSH_DELAY);
                self.persist();
            }
        }
        let sync = &self.sound_state.sync;
        if self.loaded
            && self.status.playing
            && sync.due.is_none()
            && sync
                .last_save
                .is_none_or(|t| t.elapsed() >= PROGRESS_INTERVAL)
        {
            self.note_queue_edit(self.status.position, true);
            self.persist();
            return;
        }
        if self.offline
            || sync.due.is_none_or(|due| Instant::now() < due)
            || self.preparing.is_some()
        {
            return;
        }
        let generation = sync.generation;
        self.sound_state.sync.due = None;
        let Some(current) = self
            .account
            .queue
            .current()
            .filter(|t| eligible(&self.account, t))
        else {
            return;
        };
        let ids = library_ids(&self.account);
        let id = current.id.clone();
        let client = self.client().unwrap().clone();
        let ledger = &mut self.account.queue_ledger;
        if self.loaded {
            ledger.position_ms = (self.status.position.max(0.) * 1000.).round() as u64;
        }
        let changed = ledger.changed_ms;
        let position = ledger.position_ms;
        self.sound_state.sync.sending = true;
        self.jobs.run(
            Group::Browse,
            move || client.save_queue(&ids, &id, position),
            move |app, result| {
                let sync = &mut app.sound_state.sync;
                if sync.generation != generation {
                    return;
                }
                sync.sending = false;
                if result.is_ok() {
                    sync.retry = Duration::ZERO;
                    app.account.queue_ledger.synced_ms = changed;
                    app.persist();
                } else if sync.due.is_none() {
                    sync.retry =
                        (sync.retry * 2).clamp(Duration::from_secs(30), Duration::from_secs(600));
                    sync.due = Some(Instant::now() + sync.retry);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            ..Default::default()
        }
    }

    #[test]
    fn earlier_client_sessions_restore_in_place_and_sync_is_opt_in() {
        let root = tempfile::tempdir().unwrap();
        let server = serde_json::json!({
            "base":"https://example.invalid", "kind":"navidrome",
            "username":"test","credentials":{"Token":{"salt":"test","token":"test"}}
        });
        let client: Client = serde_json::from_value(server.clone()).unwrap();
        let profile = serde_json::json!({"source":"Navidrome","address":"https://example.invalid","user":"test"});
        let before = serde_json::json!({"Server":server});
        let path = root.path().join("session.json");
        storage::write(&path, &before).unwrap();
        storage::write(
            &root.path().join("preferences.json"),
            &serde_json::json!({
                "language":"ru","profiles":[profile],"show_quality":false,"scrobble":false
            }),
        )
        .unwrap();
        let library = Library::new(root.path(), &client.scope());
        storage::write(
            &storage::account_path(root.path(), &library.scope()),
            &serde_json::json!({
                "queue":{"cursor":0,"tracks":[{"id":"song","bitrate":192,"suffix":"mp3"}]},
                "searches":["prior"], "ratings":{"song":5}
            }),
        )
        .unwrap();
        let mut app = Rustio::new(egui::Context::default(), root.path().into(), "en");
        assert_eq!(app.client().unwrap().scope(), client.scope());
        assert_eq!(app.prefs.language, "ru");
        assert!(!app.prefs.show_quality && !app.prefs.scrobble);
        assert_eq!(app.account.searches, ["prior"]);
        assert_eq!(app.account.ratings["song"], 5);
        let t = app.account.queue.current().unwrap();
        assert_eq!(t.id, "song");
        assert_eq!(t.bitrate, 192);
        assert!(t.replay_gain.empty());
        assert_eq!(app.prefs.sound, crate::sound::Sound::default());
        app.sync_tick();
        assert!(!app.loaded && !app.sound_state.sync.started && !app.sound_state.sync.sending);
        assert_eq!(storage::read::<serde_json::Value>(&path).unwrap(), before);
    }

    #[test]
    fn inactive_sound_edits_never_upload_during_restore() {
        let root = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(egui::Context::default(), root.path().into(), "ru");
        let client: Client = serde_json::from_value(serde_json::json!({
            "base":"https://example.invalid", "kind":"navidrome",
            "username":"test","credentials":{"ApiKey":"test"}
        }))
        .unwrap();
        app.catalog = Some(Catalog {
            client: Some(client),
            files: Library::new(root.path(), "test"),
            tracks: Default::default(),
            downloads: Default::default(),
        });
        app.account.queue.play(vec![track("1")], 0);
        app.prefs.sound.queue_sync = "server".into();
        app.sound_state.sync = QueueSync {
            policy: "server".into(),
            restoring: true,
            started: true,
            signature: Some(signature(&app.account)),
            ..Default::default()
        };
        app.prefs.sound.preamp = -2;
        app.apply_sound();
        assert!(app.sound_state.sync.restoring);
        assert!(app.sound_state.sync.due.is_none());
        assert!(!app.sound_state.sync.sending);
        assert!(!app.account.queue_ledger.pending());
        assert!(!app.loaded && !app.starting());
        app.account.queue.append(vec![track("2")]);
        app.sync_player(true);
        assert!(app.sound_state.sync.due.is_some());
        assert!(app.account.queue_ledger.pending());
        app.prefs.sound.queue_sync = "off".into();
        app.apply_sound();
        assert!(app.sound_state.sync.due.is_none());
        assert!(!app.sound_state.sync.restoring);
    }

    #[test]
    fn restoring_matching_queue_keeps_local_entries_and_does_not_play() {
        let mut a = Account::default();
        let mut podcast = track("private");
        podcast.podcast = true;
        a.queue.play_from(
            vec![track("1"), podcast, track("radio:xyz"), track("2")],
            0,
            Some("album".into()),
            Some(false),
        );
        a.queue_ledger.mark(20.);
        assert_eq!(library_ids(&a), ["1", "2"]);
        restore(&mut a, vec![track("1"), track("2")], 1, 5921);
        assert_eq!(a.queue.index(), Some(3));
        assert_eq!(a.queue.source.as_deref(), Some("album"));
        assert!(!a.queue_ledger.pending());
        assert_eq!(a.queue_ledger.position_ms, 5921);
        restore(&mut a, vec![track("3"), track("3")], 1, 10);
        assert_eq!(a.queue.index(), Some(1));
        assert_eq!(library_ids(&a), ["3", "3"]);
    }
}
