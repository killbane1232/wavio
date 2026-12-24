use crate::backend::{Stream, Track};

#[cfg(any(test, target_os = "android"))]
mod artwork;

#[derive(Debug, PartialEq)]
pub enum Event {
    Selected(usize),
    Ended,
    Error(String),
}

#[derive(Default, Debug)]
pub struct Status {
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub events: Vec<Event>,
}

#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(target_os = "android")]
use android::Engine;
#[cfg(target_os = "android")]
pub use android::{
    back_pressed, cache_artwork, equalizer, exit, init, input, insets, local_access, select_output,
};

#[cfg(target_os = "macos")]
mod apple;
#[cfg(target_os = "macos")]
mod equalization;
#[cfg(target_os = "macos")]
use apple::Engine;
#[cfg(target_os = "macos")]
pub use apple::select_output;

#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub fn select_output() -> bool {
    false
}

#[cfg(not(target_os = "android"))]
pub fn cache_artwork(_: &str, _: &str, _: &egui::ColorImage) {}

#[cfg(not(target_os = "android"))]
pub fn insets() -> [f32; 4] {
    [0.0; 4]
}

#[cfg(not(target_os = "android"))]
pub fn local_access(_: bool) -> Option<bool> {
    Some(true)
}

#[cfg(not(target_os = "android"))]
pub fn input(_: &egui::Context, _: &mut egui::RawInput) {}

#[cfg(not(target_os = "android"))]
pub fn back_pressed() -> bool {
    false
}

#[cfg(not(target_os = "android"))]
pub fn exit() {}

#[derive(Default)]
pub struct Audio {
    engine: Engine,
}

pub struct Item {
    pub stream: Stream,
    pub track: Track,
    pub volume: f32,
    pub transcode: bool,
    /// Position where a server-side transcode starts, in whole seconds.
    pub offset: u64,
}

type Items = Vec<Item>;

impl Audio {
    pub fn set_scope(&mut self, _scope: &str) {
        #[cfg(target_os = "android")]
        self.engine.set_scope(_scope);
    }

    pub fn set_queue(&mut self, items: Items, start: usize, repeat_one: bool, repeat_all: bool) {
        if start >= items.len() {
            return self.stop();
        }
        self.engine
            .queue(items, start, repeat_one, repeat_all, false);
    }

    pub fn update_queue(&mut self, items: Items, start: usize, repeat_one: bool, repeat_all: bool) {
        if start >= items.len() {
            return self.stop();
        }
        self.engine
            .queue(items, start, repeat_one, repeat_all, true);
    }

    pub fn seek(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.engine.seek((seconds.max(0.0) * 1000.0).round() as i64);
        }
    }

    pub fn set_sound(&mut self, sound: &crate::sound::Sound, track: &Track) {
        #[cfg(target_os = "macos")]
        self.engine.set_eq(sound.eq);
        self.engine.volume(sound.volume(track));
    }

    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.engine.set_speed(speed.clamp(0.25, 4.0));
        }
    }

    pub fn sleep(&mut self, seconds: Option<u64>) {
        self.engine.sleep(seconds);
    }

    pub fn pause(&mut self) {
        self.engine.pause();
    }

    pub fn resume(&mut self) {
        self.engine.resume();
    }

    pub fn stop(&mut self) {
        self.engine.stop();
    }

    pub fn poll(&mut self) -> Status {
        self.engine.poll()
    }
}

#[cfg(not(any(target_os = "android", target_os = "macos")))]
#[derive(Default)]
struct Engine(Status);

#[cfg(not(any(target_os = "android", target_os = "macos")))]
impl Engine {
    fn queue(&mut self, _: Items, _: usize, _: bool, _: bool, _: bool) {
        self.0
            .events
            .push(Event::Error("Playback requires Android or macOS".into()));
    }
    fn seek(&self, _: i64) {}
    fn set_speed(&self, _: f32) {}
    fn volume(&self, _: f32) {}
    fn sleep(&self, _: Option<u64>) {}
    fn pause(&self) {}
    fn resume(&self) {}
    fn stop(&mut self) {
        self.0 = Status::default();
    }
    fn poll(&mut self) -> Status {
        std::mem::take(&mut self.0)
    }
}
