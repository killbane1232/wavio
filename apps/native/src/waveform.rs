//! Waveforms are optional. Only analyze a track after it has started, and
//! persist just the normalized peaks, never a second copy of the recording.
use crate::{
    app::Rustio,
    backend::{Stream, Track},
    catalog::Catalog,
    worker::Group,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use symphonia::core::{audio::SampleBuffer, io::MediaSourceStream, probe::Hint};

const SAMPLES: usize = 512;
const LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub struct State {
    id: String,
    pub peaks: Vec<u8>,
    ticket: Arc<()>,
}
fn key(root: &Path, scope: &str, t: &Track) -> PathBuf {
    let mut hash = Sha256::new();
    for field in [scope, &t.id, &t.album, &t.title, &t.duration.to_string()] {
        hash.update(field.as_bytes());
        hash.update([0]);
    }
    root.join("waveforms")
        .join(format!("{:x}", hash.finalize()))
}

impl Rustio {
    pub fn clear_waves(&mut self) {
        self.wave = State::default();
        let path = self.root.join("waveforms");
        self.jobs.run(
            Group::Write,
            move || match std::fs::remove_dir_all(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            },
            |app, res| match res {
                Ok(()) => app.tell(
                    app.t("settings.playbackSettings.waveformCacheSuccessMessage")
                        .to_owned(),
                ),
                Err(e) => app.tell(e.to_string()),
            },
        );
    }

    pub fn wave_tick(&mut self) {
        let Some(t) = self.account.queue.current() else {
            return;
        };
        if !self.prefs.player.waveform
            || t.spoken()
            || self.is_radio(t)
            || !(1..=900).contains(&t.duration)
        {
            if !self.wave.id.is_empty() {
                self.wave = State::default();
            }
            return;
        }
        if self.wave.id == t.id {
            return;
        }
        if !self.wave.id.is_empty() {
            self.wave = State::default();
        }
        if !self.status.playing || self.status.position < 3. {
            return;
        }
        let Some(c) = self.catalog.clone() else {
            return;
        };
        let track = t.clone();
        let path = key(&self.root, &c.files.scope(), t);
        let remote = !self.offline && crate::platform::network().wifi();
        self.wave.id.clone_from(&track.id);
        let ticket = Arc::downgrade(&self.wave.ticket);
        let alive = ticket.clone();
        self.jobs.run(
            Group::Transfers,
            move || {
                if let Ok(file) = File::open(&path) {
                    let mut bytes = Vec::new();
                    if file
                        .take(SAMPLES as u64 + 1)
                        .read_to_end(&mut bytes)
                        .is_ok()
                        && bytes.len() == SAMPLES
                    {
                        return (bytes, None);
                    }
                }
                if alive.strong_count() == 0 {
                    return (vec![], None);
                }
                let result = audio_file(&c, &track, remote)
                    .and_then(|f| analyze(f, || alive.strong_count() > 0));
                (result.unwrap_or_default(), Some(path))
            },
            move |app, (peaks, path)| {
                if ticket.strong_count() == 0 {
                    return;
                }
                if let Some(path) = path
                    && !peaks.is_empty()
                {
                    let bytes = peaks.clone();
                    app.jobs
                        .run(Group::Write, move || write(&path, &bytes), |_, _| {});
                }
                app.wave.peaks = peaks;
            },
        );
    }
}
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(bytes)?;
    f.persist(path)?;
    Ok(())
}

fn audio_file(c: &Catalog, track: &Track, remote: bool) -> Option<File> {
    let source = c
        .files
        .playable_stream(track, false, crate::offline::CachePolicy::Offline);
    if let Some(ref stream) = source
        && let Ok(url) = url::Url::parse(&stream.url)
        && let Ok(path) = url.to_file_path()
    {
        return File::open(path).ok();
    }
    if !remote || !crate::platform::network().wifi() {
        return None;
    }
    let Stream { url, headers } =
        source.or_else(|| Some(c.client.as_ref()?.stream_as(&track.id, "mp3", 64)))?;
    let http = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .ok()?;
    let mut request = http.get(url);
    for (name, value) in headers {
        request = request.header(name, value)
    }
    let mut response = crate::transport::send(request.timeout(Duration::from_secs(60)))
        .ok()?
        .error_for_status()
        .ok()?;
    if response.content_length().is_some_and(|len| len > LIMIT) {
        return None;
    }
    let mut f = tempfile::tempfile().ok()?;
    let mut buffer = [0; 32 * 1024];
    let mut total = 0;
    loop {
        let n = response.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        total += n;
        if total as u64 > LIMIT || !crate::platform::network().wifi() {
            return None;
        }
        f.write_all(&buffer[..n]).ok()?;
    }
    std::io::Seek::rewind(&mut f).ok()?;
    Some(f)
}

fn analyze(file: File, active: impl Fn() -> bool) -> Option<Vec<u8>> {
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &Default::default(),
            &Default::default(),
        )
        .ok()?
        .format;
    let track = format.default_track()?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &Default::default())
        .ok()?;
    let mut envelope = vec![];
    let mut peak = 0f32;
    let mut count = 0usize;
    while let Ok(packet) = format.next_packet() {
        if !active() || envelope.len() > 92000 {
            return None;
        }
        if packet.track_id() != id {
            continue;
        }
        let Ok(audio) = decoder.decode(&packet) else {
            continue;
        };
        let spec = *audio.spec();
        let window = (spec.rate as usize / 100).max(1) * spec.channels.count();
        let mut buffer = SampleBuffer::<f32>::new(audio.capacity() as u64, spec);
        buffer.copy_interleaved_ref(audio);
        for sample in buffer.samples() {
            peak = peak.max(sample.abs());
            count += 1;
            if count >= window {
                envelope.push(peak);
                peak = 0.;
                count = 0;
            }
        }
    }
    if count > 0 {
        envelope.push(peak);
    }
    compress(&envelope)
}
fn compress(peaks: &[f32]) -> Option<Vec<u8>> {
    if peaks.is_empty() {
        return None;
    }
    let max = peaks.iter().copied().fold(0f32, f32::max).max(0.00001);
    Some(
        (0..SAMPLES)
            .map(|i| {
                let first = i * peaks.len() / SAMPLES;
                let end = ((i + 1) * peaks.len() / SAMPLES).max(first + 1);
                let v = peaks[first..end].iter().copied().fold(0f32, f32::max);
                ((v / max).sqrt() * 255.).round() as u8
            })
            .collect(),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peaks_keep_timeline_and_account_isolation() {
        let peaks = compress(&[0., 1., 0.25, 0.]).unwrap();
        assert_eq!(peaks.len(), 512);
        assert_eq!(
            [peaks[50], peaks[130], peaks[300], peaks[511]],
            [0, 255, 128, 0]
        );
        assert!(compress(&[]).is_none());
        let dir = tempfile::tempdir().unwrap();
        let t = Track {
            id: "../test".into(),
            ..Default::default()
        };
        let path = key(dir.path(), "a", &t);
        write(&path, &peaks).unwrap();
        assert!(!key(dir.path(), "b", &t).exists());
        assert_eq!(std::fs::read(path).unwrap(), peaks);
    }
}
