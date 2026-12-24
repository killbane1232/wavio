use super::*;
use rand::seq::SliceRandom;

fn music(t: &Track) -> bool {
    !t.spoken() && !t.id.starts_with("radio:")
}

fn local_candidates(tracks: &[Track], seed: &Track, blocked: &HashSet<String>) -> Vec<Track> {
    let mut candidates: Vec<_> = tracks
        .iter()
        .filter(|t| music(t) && !blocked.contains(&t.id))
        .filter(|t| {
            (!seed.artist.is_empty() && seed.artist.eq_ignore_ascii_case(&t.artist))
                || (!seed.genre.is_empty() && seed.genre.eq_ignore_ascii_case(&t.genre))
        })
        .collect();
    let mut rng = rand::thread_rng();
    candidates
        .partial_shuffle(&mut rng, 20)
        .0
        .iter()
        .map(|t| (*t).clone())
        .collect()
}

impl Rustio {
    // When the user reached the end before recommendations arrived, an explicit play,
    // seek, or new selection must cancel any pending automatic advance.
    pub(super) fn extend_if_needed(&mut self, ended: bool) {
        let q = &self.account.queue;
        if !self.prefs.sound.endless
            || !self.loaded
            || q.repeat != Repeat::Off
            || !q.current().is_some_and(music)
        {
            self.sound_state.endless = Default::default();
            return;
        }
        let Some(seed) = q.tracks().last().filter(|t| music(t)) else {
            return;
        };
        let ahead = q.tracks().len() - q.index().unwrap() - 1;
        let state = &mut self.sound_state.endless;
        if state.seed.as_ref() == Some(&seed.id) {
            if state.fetching && ended && ahead == 0 {
                state.waiting = true;
            }
            return;
        }
        let Some(c) = &self.catalog else {
            return;
        };
        let prefetch = !self.offline
            && c.client.is_some()
            && self.prefs.downloads.cache
            && ahead < self.prefs.downloads.cache_count
            && self.prefs.downloads.allow_cache();
        if !prefetch
            && (ahead > 0
                || !ended
                    && (self.duration() <= 0. || self.duration() - self.status.position > 20.))
        {
            return;
        }
        let offline = self.offline;
        let c = c.clone();
        let seed = seed.clone();
        let mut blocked: HashSet<_> = q.tracks().iter().map(|t| t.id.clone()).collect();
        let state = &mut self.sound_state.endless;
        state.seed = Some(seed.id.clone());
        state.waiting = ended && ahead == 0;
        state.fetching = true;
        state.token = Arc::new(());
        let token = Arc::downgrade(&state.token);
        self.jobs.run(
            Group::Browse,
            move || {
                let mut tracks = if let Some(client) = &c.client
                    && !offline
                {
                    client.continuation(&seed, &blocked)
                } else {
                    local_candidates(
                        if offline { &c.downloads } else { &c.tracks },
                        &seed,
                        &blocked,
                    )
                };
                tracks.retain(|t| music(t) && blocked.insert(t.id.clone()));
                tracks.truncate(20);
                (seed.id, tracks)
            },
            move |app, (id, mut fetched)| {
                if token.upgrade().is_none() {
                    return;
                }
                let state = &mut app.sound_state.endless;
                state.fetching = false;
                let resume = std::mem::take(&mut state.waiting);
                let q = &mut app.account.queue;
                if !app.loaded
                    || !app.prefs.sound.endless
                    || q.repeat != Repeat::Off
                    || q.tracks().last().is_none_or(|t| t.id != id)
                {
                    return;
                }
                let ids: HashSet<_> = q.tracks().iter().map(|t| &t.id).collect();
                fetched.retain(|t| !ids.contains(&t.id));
                if q.enqueue_end(fetched) == 0 {
                    return;
                }
                if resume && q.current().is_some_and(|t| t.id == id) && q.advance() {
                    app.sync_player(false);
                } else {
                    app.sync_player(true);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_radio_preserves_seed_genre_and_skips_spoken_audio_and_queued_songs() {
        let seed = Track {
            id: "1".into(),
            genre: "Jazz".into(),
            artist: "Example".into(),
            ..Default::default()
        };
        let library = vec![
            seed.clone(),
            Track {
                id: "2".into(),
                genre: "jazz".into(),
                ..Default::default()
            },
            Track {
                id: "3".into(),
                artist: "Example".into(),
                podcast: true,
                ..Default::default()
            },
            Track {
                id: "4".into(),
                genre: "Metal".into(),
                ..Default::default()
            },
        ];
        let tracks = local_candidates(&library, &seed, &HashSet::from([seed.id.clone()]));
        assert_eq!(tracks, vec![library[1].clone()]);
        assert!(local_candidates(&[], &seed, &HashSet::new()).is_empty());
    }
}
