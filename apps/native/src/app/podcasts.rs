use super::{Rustio, Track};

// Missing means unplayed. Zero is reserved for a finished episode, including
// feeds that never supplied a duration. Other positions are in milliseconds.
const FINISHED: u64 = 0;
const MIN_POSITION: u64 = 20_000;
const END_GUARD: u64 = 30_000;
const INTERVAL: u64 = 10_000;

impl Rustio {
    pub fn resume_position(&self, track: &Track) -> Option<f64> {
        let position = *self.account.podcast_progress.get(&track.id)?;
        (track.spoken() && position >= MIN_POSITION).then_some(position as f64 / 1000.)
    }

    pub fn episode_finished(&self, track: &Track) -> bool {
        track.spoken() && self.account.podcast_progress.get(&track.id) == Some(&FINISHED)
    }

    pub fn save_podcast_progress(&mut self, finished: bool) {
        let Some(track) = self.account.queue.current().filter(|t| t.spoken()) else {
            return;
        };
        let position = self.status.position;
        if !finished && (!position.is_finite() || position <= 0.) {
            return;
        }
        let at = (position * 1000.).round() as u64;
        let duration = (self.duration() * 1000.).round() as u64;
        let value = if finished || duration > 0 && at.saturating_add(END_GUARD) >= duration {
            FINISHED
        } else if at < MIN_POSITION {
            // The player initially reports zero while the restore seek is pending.
            return;
        } else {
            at
        };
        let previous = self.account.podcast_progress.get(&track.id).copied();
        if previous == Some(value) {
            return;
        }
        self.account
            .podcast_progress
            .insert(track.id.clone(), value);
        // Keep the latest value in memory so queue changes flush the exact point.
        // Avoid serializing the entire account on each playback poll.
        if !self.status.playing
            || value == FINISHED
            || previous.is_none_or(|old| old / INTERVAL != value / INTERVAL)
        {
            self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(duration: u64) -> Track {
        Track {
            id: "episode".into(),
            podcast: true,
            duration,
            ..Default::default()
        }
    }

    #[test]
    fn short_samples_and_pending_seeks_do_not_replace_resume_points() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Default::default(), dir.path().into(), "ru");
        let track = episode(500);
        app.account.queue.play(vec![track.clone()], 0);
        app.status.playing = true;
        app.status.position = 19.;
        app.save_podcast_progress(false);
        assert_eq!(app.resume_position(&track), None);
        for seconds in [20., 24.625, 42.875] {
            app.status.position = seconds;
            app.save_podcast_progress(false);
            assert_eq!(app.resume_position(&track), Some(seconds));
        }
        for seconds in [0., f64::NAN, 1.] {
            app.status.position = seconds;
            app.save_podcast_progress(false);
            assert_eq!(app.resume_position(&track), Some(42.875));
        }
        app.status.duration = 100.;
        app.status.position = 70.;
        app.save_podcast_progress(false);
        assert!(app.episode_finished(&track));
        assert_eq!(app.resume_position(&track), None);
    }

    #[test]
    fn explicit_completion_handles_unknown_length_and_excludes_music() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(Default::default(), dir.path().into(), "en");
        let track = episode(0);
        let song = Track {
            podcast: false,
            ..track.clone()
        };
        app.account.queue.play(vec![track.clone()], 0);
        app.status.position = 83.;
        app.save_podcast_progress(false);
        assert_eq!(app.resume_position(&track), Some(83.));
        assert_eq!(app.resume_position(&song), None);
        app.save_podcast_progress(true);
        assert!(app.episode_finished(&track));
        app.account.queue.play(vec![song], 0);
        app.save_podcast_progress(false);
        assert!(app.episode_finished(&track));
    }
}
