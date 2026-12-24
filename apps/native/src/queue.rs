use crate::backend::Track;
use rand::{Rng, seq::SliceRandom};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::Range;

pub(crate) const MAX_TRACKS: usize = 1000;
const MAX_SHUFFLED_SOURCES: usize = 500;

pub fn window(len: usize, index: usize) -> Range<usize> {
    let start = index.min(len.saturating_sub(MAX_TRACKS));
    start..(start + MAX_TRACKS).min(len)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Queue {
    tracks: Vec<Track>,
    cursor: Option<usize>,
    manual: usize,
    // Source positions per occurrence. Two copies of the same song can be queued independently.
    ranks: Vec<usize>,
    shuffled_sources: Vec<String>,
    pub source: Option<String>,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub remove_played: bool,
}

impl Queue {
    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn index(&self) -> Option<usize> {
        self.cursor.filter(|&i| i < self.tracks.len())
    }

    pub fn current(&self) -> Option<&Track> {
        self.index().map(|i| &self.tracks[i])
    }

    pub fn cycle_repeat(&mut self) {
        self.repeat = match self.repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        };
    }

    pub fn shuffle_for(&self, source: &str) -> bool {
        self.shuffled_sources.iter().any(|name| name == source)
    }

    pub fn set_source_shuffle(&mut self, source: &str, enabled: bool) {
        if self.source.as_deref() == Some(source) {
            self.set_shuffle(enabled);
        } else {
            self.remember_shuffle(source, enabled);
        }
    }

    fn remember_shuffle(&mut self, source: &str, enabled: bool) {
        self.shuffled_sources.retain(|name| name != source);
        if enabled {
            self.shuffled_sources.push(source.to_owned());
            if self.shuffled_sources.len() > MAX_SHUFFLED_SOURCES {
                self.shuffled_sources.remove(0);
            }
        }
    }

    #[cfg(test)]
    pub fn play(&mut self, tracks: Vec<Track>, index: usize) {
        self.play_from(tracks, index, None, None);
    }

    pub fn play_from(
        &mut self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
        shuffle: Option<bool>,
    ) {
        self.clear();
        self.source = source;
        if tracks.is_empty() {
            return;
        }
        let index = index.min(tracks.len() - 1);
        let start = window(tracks.len(), index).start;
        self.tracks = tracks.into_iter().skip(start).take(MAX_TRACKS).collect();
        self.cursor = Some(index - start);
        self.shuffle = shuffle.unwrap_or_else(|| {
            self.source
                .as_deref()
                .map_or(self.shuffle, |s| self.shuffle_for(s))
        });
        if let Some(source) = self.source.clone() {
            self.remember_shuffle(&source, self.shuffle);
        }
        if self.shuffle {
            self.ranks = (0..self.tracks.len()).collect();
            self.tracks.swap(0, index - start);
            self.ranks.swap(0, index - start);
            self.cursor = Some(0);
            self.shuffle_tail(1);
        }
    }

    pub fn select(&mut self, index: usize) {
        self.jump(self.tracks.len().checked_sub(1).map(|last| index.min(last)));
    }

    fn jump(&mut self, index: Option<usize>) {
        let lane = self.manual_lane();
        self.cursor = index;
        let next = self.next_slot();
        self.manual = if lane.contains(&next) {
            lane.end - next
        } else {
            0
        };
    }

    fn next_slot(&self) -> usize {
        self.index().map_or(0, |i| i + 1)
    }

    pub fn manual_lane(&self) -> Range<usize> {
        let start = self.next_slot();
        start..start.saturating_add(self.manual).min(self.tracks.len())
    }

    pub fn clear(&mut self) {
        self.cursor = None;
        self.source = None;
        self.tracks.clear();
        self.ranks.clear();
        self.manual = 0;
    }

    pub fn clear_upcoming(&mut self) {
        let lane = self.manual_lane();
        if lane.is_empty() {
            self.drain(lane.start..self.tracks.len());
        } else {
            self.drain(lane);
        }
    }

    pub fn insert_next(&mut self, tracks: Vec<Track>) -> usize {
        self.insert(self.next_slot(), tracks, true)
    }

    pub fn append(&mut self, tracks: Vec<Track>) -> usize {
        self.insert(self.manual_lane().end, tracks, true)
    }

    pub fn restore_upcoming(&mut self, index: usize, track: Track, manual: bool) {
        let lane = self.manual_lane();
        let at = if manual {
            index.clamp(lane.start, lane.end)
        } else {
            index.clamp(lane.end, self.tracks.len())
        };
        self.insert(at, vec![track], manual);
    }

    pub fn enqueue_end(&mut self, tracks: Vec<Track>) -> usize {
        self.insert(self.tracks.len(), tracks, false)
    }

    fn insert(&mut self, mut at: usize, mut tracks: Vec<Track>, manual: bool) -> usize {
        tracks.truncate(MAX_TRACKS - usize::from(!self.tracks.is_empty()));
        let count = tracks.len();
        if count == 0 {
            return 0;
        }
        // Evict history first, then the far end, keeping the cursor and the full new batch.
        let overflow = (self.tracks.len() + count).saturating_sub(MAX_TRACKS);
        if overflow > 0 {
            let history = overflow.min(self.index().unwrap_or(0));
            self.drain(0..history);
            at -= history;
            let keep = MAX_TRACKS - count;
            self.drain(keep..self.tracks.len());
            at = at.min(keep);
        }
        if self.shuffle {
            self.ensure_ranks();
            let rank = if manual {
                self.index()
                    .map_or(0, |i| (self.ranks[i] + at - i).min(self.tracks.len()))
            } else {
                self.tracks.len()
            };
            for r in &mut self.ranks {
                if *r >= rank {
                    *r += count;
                }
            }
            self.ranks.splice(at..at, rank..rank + count);
        }
        self.tracks.splice(at..at, tracks);
        if manual {
            self.manual = self.manual.saturating_add(count);
        }
        if self.index().is_none() {
            self.select(0);
        }
        count
    }

    pub fn set_starred(&mut self, id: &str, starred: bool) {
        for track in self.tracks.iter_mut().filter(|t| t.id == id) {
            track.starred = starred;
        }
    }

    pub fn remove(&mut self, at: usize) {
        if at < self.tracks.len() {
            self.drain(at..at + 1);
        }
    }

    fn drain(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let lane = self.manual_lane();
        let cursor = self.index();
        let skipped = lane
            .end
            .min(range.end)
            .saturating_sub(lane.start.max(range.start));
        self.manual = lane.len() - skipped;
        if self.shuffle {
            self.ensure_ranks();
            let mut dropped: Vec<_> = self.ranks.drain(range.clone()).collect();
            dropped.sort_unstable();
            for rank in &mut self.ranks {
                *rank -= dropped.partition_point(|removed| removed < rank);
            }
        }
        self.tracks.drain(range.clone());
        self.cursor = cursor.and_then(|i| {
            let last = self.tracks.len().checked_sub(1)?;
            let removed_before = i.min(range.end).saturating_sub(range.start);
            if range.contains(&i) && self.manual > 0 {
                self.manual -= 1;
            }
            Some((i - removed_before).min(last))
        });
    }

    pub fn move_track(&mut self, from: usize, to: usize) {
        if from == to || from >= self.tracks.len() || to >= self.tracks.len() {
            return;
        }
        let lane = self.manual_lane();
        let mut flags: Vec<_> = (0..self.tracks.len()).map(|i| lane.contains(&i)).collect();
        let flag = flags.remove(from);
        flags.insert(to, flag);
        if self.shuffle {
            self.ensure_ranks();
            let rank = self.ranks.remove(from);
            self.ranks.insert(to, rank);
        }
        let track = self.tracks.remove(from);
        self.tracks.insert(to, track);
        self.cursor = self.index().map(|i| {
            if i == from {
                to
            } else if from < i && i <= to {
                i - 1
            } else if to <= i && i < from {
                i + 1
            } else {
                i
            }
        });
        self.manual = flags[self.next_slot()..]
            .iter()
            .take_while(|&&flag| flag)
            .count();
    }

    pub fn move_upcoming(&mut self, from: usize, to: usize) {
        let lane = self.manual_lane();
        let count = self.tracks.len() - lane.start + usize::from(!lane.is_empty());
        if from == to || from >= count || to >= count {
            return;
        }
        let mut manual = lane.len();
        if manual != 0 && from == manual {
            self.manual = to;
            return;
        }
        let old_index = lane.start + from - usize::from(manual > 0 && from > manual);
        if manual > 0 {
            if from < manual && to >= manual {
                manual -= 1;
            } else if from > manual && to <= manual {
                manual += 1;
            }
        }
        let new_index = lane.start + to - usize::from(!lane.is_empty() && to > manual);
        self.move_track(old_index, new_index);
        self.manual = manual;
    }

    fn ensure_ranks(&mut self) {
        let n = self.tracks.len();
        let mut seen = vec![false; n];
        if self.ranks.len() != n
            || self
                .ranks
                .iter()
                .any(|&r| r >= n || std::mem::replace(&mut seen[r], true))
        {
            self.ranks = (0..n).collect();
        }
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle == enabled {
            return;
        }
        self.shuffle = enabled;
        if let Some(source) = self.source.clone() {
            self.remember_shuffle(&source, enabled);
        }
        if enabled {
            self.ranks = (0..self.tracks.len()).collect();
            self.shuffle_tail(self.manual_lane().end);
        } else {
            self.ensure_ranks();
            let lane = self.manual_lane();
            let current = self.index().map(|i| self.ranks[i]);
            let manual: Vec<_> = self.tracks.drain(lane.clone()).collect();
            self.ranks.drain(lane);
            let mut ordered: Vec<_> = self.ranks.drain(..).zip(self.tracks.drain(..)).collect();
            ordered.sort_by_key(|(rank, _)| *rank);
            self.cursor = ordered.iter().position(|(rank, _)| Some(*rank) == current);
            self.tracks
                .extend(ordered.into_iter().map(|(_, track)| track));
            let at = self.next_slot();
            self.tracks.splice(at..at, manual);
        }
    }

    fn shuffle_tail(&mut self, from: usize) {
        let mut rng = rand::thread_rng();
        self.ensure_ranks();
        let mut groups = HashMap::<String, Vec<(Track, usize)>>::new();
        for (i, (track, rank)) in self
            .tracks
            .drain(from..)
            .zip(self.ranks.drain(from..))
            .enumerate()
        {
            let artist = if !track.artist_id.is_empty() {
                format!("id:{}", track.artist_id)
            } else if !track.artist.is_empty() {
                format!("name:{}", track.artist)
            } else {
                format!("solo:{i}")
            };
            groups.entry(artist).or_default().push((track, rank));
        }
        let mut placed = Vec::new();
        for mut group in groups.into_values() {
            group.shuffle(&mut rng);
            let spacing = 1.0 / group.len() as f64;
            let offset = rng.gen_range(0.0..spacing);
            for (i, item) in group.into_iter().enumerate() {
                placed.push((
                    offset + (i as f64 + rng.gen_range(-0.1..0.1)) * spacing,
                    item,
                ));
            }
        }
        placed.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, (track, rank)) in placed {
            self.tracks.push(track);
            self.ranks.push(rank);
        }
    }

    #[cfg(test)]
    pub fn peek_next(&self) -> Option<&Track> {
        let i = self.index()?;
        if self.repeat == Repeat::One {
            return self.current();
        }
        if let Some(track) = self.tracks.get(i + 1) {
            return Some(track);
        }
        if self.remove_played {
            return self.tracks.get(i.checked_sub(1)?);
        }
        if self.repeat == Repeat::All && !self.shuffle {
            return self.tracks.first();
        }
        None
    }

    pub fn advance(&mut self) -> bool {
        let Some(i) = self.index() else {
            self.select(0);
            return self.index().is_some();
        };
        if self.repeat == Repeat::One {
            return true;
        }
        if self.remove_played {
            self.remove(i);
        } else if i + 1 < self.tracks.len() {
            self.select(i + 1);
        } else if self.repeat == Repeat::All {
            if self.shuffle {
                let last = self.tracks[i].id.clone();
                self.shuffle_tail(0);
                if self.tracks[0].id == last
                    && let Some(j) = self.tracks.iter().position(|t| t.id != last)
                {
                    self.tracks.swap(0, j);
                    self.ranks.swap(0, j);
                }
            }
            self.select(0);
        } else {
            self.jump(None);
        }
        self.index().is_some()
    }

    pub fn previous(&mut self) -> bool {
        let target = match self.index() {
            None => self.tracks.first().map(|_| 0),
            Some(i) if self.repeat == Repeat::One => Some(i),
            Some(0) if self.repeat == Repeat::All => Some(self.tracks.len() - 1),
            Some(i) => i.checked_sub(1),
        };
        self.jump(target);
        self.index().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracks(ids: &[&str]) -> Vec<Track> {
        ids.iter()
            .map(|&id| Track {
                id: id.into(),
                ..Default::default()
            })
            .collect()
    }

    fn ids(queue: &Queue) -> Vec<&str> {
        queue.tracks().iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn toggling_shuffle_on_another_screen_preserves_current_order() {
        let mut q = Queue::default();
        q.play_from(tracks(&["a", "b", "c"]), 1, Some("album".into()), None);
        q.set_source_shuffle("downloads", true);
        assert_eq!(ids(&q), ["a", "b", "c"]);
        assert!(!q.shuffle);
        q.play_from(tracks(&["a", "b", "c"]), 1, Some("downloads".into()), None);
        assert!(q.shuffle);
        assert_eq!(q.current().unwrap().id, "b");
        q.set_source_shuffle("downloads", false);
        assert!(!q.shuffle_for("downloads"));
        assert_eq!(ids(&q), ["a", "b", "c"]);
    }

    #[test]
    fn manual_lane_is_fifo_and_play_next_takes_priority() {
        let mut q = Queue::default();
        q.play(tracks(&["a", "b", "c"]), 0);
        q.append(tracks(&["x", "y"]));
        q.insert_next(tracks(&["z"]));
        q.enqueue_end(tracks(&["d"]));
        assert_eq!(ids(&q), ["a", "z", "x", "y", "b", "c", "d"]);
        q.advance();
        assert_eq!(q.manual_lane(), 2..4);
        q.clear_upcoming();
        assert_eq!(ids(&q), ["a", "z", "b", "c", "d"]);
        q.clear_upcoming();
        assert_eq!(ids(&q), ["a", "z"]);
        assert_eq!(q.current().unwrap().id, "z");
    }

    #[test]
    fn reorder_and_remove_preserve_the_playing_occurrence() {
        let mut q = Queue::default();
        q.play(tracks(&["a", "b", "a", "c"]), 2);
        q.move_track(3, 0);
        assert_eq!(q.index(), Some(3));
        q.remove(1);
        assert_eq!(q.index(), Some(2));
        q.move_track(2, 1);
        q.append(tracks(&["m", "n"]));
        q.remove(1);
        assert_eq!(ids(&q), ["c", "m", "n", "b"]);
        assert_eq!(q.manual_lane(), 2..3);
        q.previous();
        assert!(q.manual_lane().is_empty());
    }

    #[test]
    fn shuffle_rehydrates_duplicates_and_manual_additions() {
        let mut q = Queue::default();
        q.play_from(
            tracks(&["a", "b", "a", "c", "d"]),
            2,
            Some("P".into()),
            Some(true),
        );
        assert_eq!(q.index(), Some(0));
        assert_eq!(q.current().unwrap().id, "a");
        q.append(tracks(&["z"]));
        q.insert_next(tracks(&["y"]));
        q.set_starred("a", true);
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        q.set_shuffle(false);
        assert_eq!(ids(&q), ["a", "b", "a", "y", "z", "c", "d"]);
        assert_eq!(q.index(), Some(2));
        assert!(q.current().unwrap().starred);
        assert_eq!(q.manual_lane(), 3..5);
        q.set_shuffle(true);
        q.play_from(tracks(&["u"]), 0, Some("Q".into()), None);
        assert!(!q.shuffle);
        q.play_from(tracks(&["z"]), 0, Some("P".into()), None);
        assert!(q.shuffle);
    }

    #[test]
    fn shuffle_preserves_history_and_matches_next_until_wrap() {
        let mut q = Queue::default();
        q.play(tracks(&["a", "b", "c", "d", "e"]), 1);
        q.set_shuffle(true);
        assert_eq!(&ids(&q)[..2], ["a", "b"]);
        q.cycle_repeat();
        for index in 2..5 {
            let expected = q.tracks()[index].clone();
            assert_eq!(q.peek_next(), Some(&expected));
            assert!(q.advance());
            assert_eq!(q.current(), Some(&expected));
        }
        let last = q.current().unwrap().clone();
        assert!(q.peek_next().is_none());
        assert!(q.advance());
        assert_ne!(q.current(), Some(&last));
        q.set_shuffle(false);
        assert_eq!(ids(&q), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn drag_across_divider_updates_the_manual_lane_and_leaves_playing_track_pinned() {
        let mut q = Queue::default();
        q.play(tracks(&["a", "b", "c"]), 0);
        q.append(tracks(&["x", "y"]));
        q.move_upcoming(0, 3);
        assert_eq!(ids(&q), ["a", "y", "b", "x", "c"]);
        assert_eq!(q.manual_lane(), 1..2);
        q.move_upcoming(4, 0);
        assert_eq!(ids(&q), ["a", "c", "y", "b", "x"]);
        assert_eq!(q.manual_lane(), 1..3);
        q.move_upcoming(2, 0);
        assert!(q.manual_lane().is_empty());
        q.move_upcoming(0, 3);
        assert_eq!(ids(&q), ["a", "y", "b", "x", "c"]);
        assert_eq!(q.index(), Some(0));
    }

    #[test]
    fn repeat_one_beats_remove_played_and_history_shrinks_from_tail() {
        let mut q = Queue::default();
        q.play(tracks(&["a", "b", "c"]), 2);
        q.remove_played = true;
        q.cycle_repeat();
        q.cycle_repeat();
        assert_eq!(q.peek_next(), q.current());
        assert!(q.advance());
        assert_eq!(q.current().unwrap().id, "c");
        q.cycle_repeat();
        assert_eq!(q.peek_next().unwrap().id, "b");
        assert!(q.advance());
        assert_eq!(ids(&q), ["a", "b"]);
        assert!(q.advance());
        assert!(!q.advance());
        assert!(q.current().is_none());
    }

    #[test]
    fn capped_window_always_keeps_requested_track_and_enqueues() {
        let mut q = Queue::default();
        q.play(
            (0..1200)
                .map(|i| Track {
                    id: i.to_string(),
                    ..Default::default()
                })
                .collect(),
            1100,
        );
        assert_eq!(q.index(), Some(900));
        q.insert_next(tracks(&["n", "m"]));
        assert_eq!(q.index(), Some(898));
        assert_eq!(q.current().unwrap().id, "1100");
        assert_eq!(q.peek_next().unwrap().id, "n");
        assert_eq!(q.tracks().last().unwrap().id, "1199");
        q.set_shuffle(true);
        let count = q.append(vec![Track::default(); 1200]);
        assert_eq!(count, MAX_TRACKS - 1);
        q.set_shuffle(false);
        assert_eq!(q.tracks().len(), MAX_TRACKS);
        assert_eq!(q.current().unwrap().id, "1100");
    }
}
