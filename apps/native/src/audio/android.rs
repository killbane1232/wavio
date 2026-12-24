use super::{Event, Items, Status, artwork};
use egui::{Context, Event as Input, Key, RawInput};
use jni::errors::{Error, Result};
use jni::objects::{JLongArray, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;
use winit::platform::android::activity::AndroidApp;

thread_local! {
    static APP: RefCell<Option<AndroidApp>> = const { RefCell::new(None) };
    static BACK: Cell<bool> = const { Cell::new(false) };
    static INSETS: Cell<[f32;4]> = const { Cell::new([0.0;4]) };
}

pub fn init(app: &AndroidApp) {
    APP.set(Some(app.clone()));
    if let Ok(path) = call(|env, activity| {
        let cache = env
            .call_method(activity, "getCacheDir", "()Ljava/io/File;", &[])?
            .l()?;
        let value = env
            .call_method(cache, "getAbsolutePath", "()Ljava/lang/String;", &[])?
            .l()?;
        let path: String = env.get_string(&JString::from(value))?.into();
        Ok(PathBuf::from(path).join("session-art"))
    }) {
        let _ = CACHE.set(path);
    }
}

static CACHE: OnceLock<PathBuf> = OnceLock::new();
static REVISION: AtomicI64 = AtomicI64::new(0);

pub fn cache_artwork(scope: &str, id: &str, image: &egui::ColorImage) {
    if let Some(dir) = CACHE.get()
        && artwork::save(dir, &artwork::name(scope, id), image).is_ok()
        && REVISION.fetch_add(1, Ordering::Release) % 16 == 0
    {
        artwork::prune(dir);
    }
}

pub(crate) fn call<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> Result<T>) -> Result<T> {
    APP.with_borrow(|app| {
        let app = app.as_ref().ok_or(Error::NullPtr("AndroidApp"))?;
        // These are borrowed global references. AndroidApp keeps both alive for the call.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }?;
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
        let mut env = vm.attach_current_thread()?;
        let result = env.with_local_frame(12, |env| f(env, &activity));
        if result.is_err() && env.exception_check()? {
            env.exception_clear()?;
        }
        result
    })
}

pub fn exit() {
    let _ = call(|env, activity| {
        env.call_method(activity, "moveTaskToBack", "(Z)Z", &[JValue::Bool(1)])?
            .z()
    });
}

pub fn local_access(request: bool) -> Option<bool> {
    let status = call(|env, activity| {
        env.call_method(
            activity,
            "localAccess",
            "(Z)I",
            &[JValue::Bool(request.into())],
        )?
        .i()
    });
    match status {
        Ok(0) => None,
        Ok(1) => Some(true),
        _ => Some(false),
    }
}

pub fn equalizer() -> bool {
    call(|env, activity| env.call_method(activity, "openEqualizer", "()Z", &[])?.z())
        .unwrap_or(false)
}

pub fn select_output() -> bool {
    call(|env, activity| env.call_method(activity, "selectOutput", "()Z", &[])?.z())
        .unwrap_or(false)
}

pub fn back_pressed() -> bool {
    BACK.replace(false)
}

pub fn insets() -> [f32; 4] {
    INSETS.get()
}

pub fn input(ctx: &Context, raw: &mut RawInput) {
    let typing = ctx.wants_keyboard_input();
    ctx.request_repaint_after(Duration::from_millis(if typing { 32 } else { 150 }));
    if raw.events.iter().any(|e| {
        matches!(
            e,
            Input::Key {
                key: Key::BrowserBack,
                pressed: true,
                ..
            }
        )
    }) {
        BACK.set(true);
    }
    let Ok(Some(message)) = call(|env, activity| {
        let value = env
            .call_method(
                activity,
                "readInput",
                "(Z)Ljava/lang/String;",
                &[JValue::Bool(typing.into())],
            )?
            .l()?;
        if value.is_null() {
            return Ok(None);
        }
        let text: String = env.get_string(&JString::from(value))?.into();
        Ok(Some(text))
    }) else {
        return;
    };
    type Update = ([f32; 4], bool, Vec<String>);
    let Ok((insets, back, edits)) = serde_json::from_str::<Update>(&message) else {
        return;
    };
    INSETS.set(insets);
    if back {
        BACK.set(true);
    }
    for edit in edits {
        let key = match edit.as_str() {
            "\u{8}" => Key::Backspace,
            "\n" => Key::Enter,
            _ => {
                raw.events.push(Input::Text(edit));
                continue;
            }
        };
        for pressed in [true, false] {
            raw.events.push(Input::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            });
        }
    }
}

#[derive(Serialize)]
struct Item<'a> {
    volume: f32,
    duration: u64,
    podcast: bool,
    transcode: bool,
    offset: u64,
    id: &'a str,
    title: &'a str,
    album: &'a str,
    artist: &'a str,
    art: Option<String>,
    url: &'a str,
    headers: &'a [(String, String)],
}

static NEXT_ID: AtomicI64 = AtomicI64::new(1);

#[derive(Default)]
pub(super) struct Engine {
    scope: String,
    art_revision: i64,
    generation: i64,
    index: usize,
    ended: bool,
    error: i64,
    pending: Vec<Event>,
}

impl Engine {
    pub fn set_scope(&mut self, scope: &str) {
        self.scope = scope.to_owned();
    }

    pub fn queue(&mut self, items: Items, start: usize, one: bool, all: bool, preserve: bool) {
        self.generation = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        self.index = start;
        self.ended = false;
        self.error = 0;
        self.pending.clear();
        let data = items
            .iter()
            .map(|item| {
                let track = &item.track;
                Item {
                    volume: item.volume,
                    transcode: item.transcode,
                    offset: item.offset,
                    duration: track.duration,
                    podcast: track.spoken(),
                    id: &track.id,
                    title: &track.title,
                    album: &track.album,
                    artist: &track.artist,
                    art: track
                        .cover
                        .as_ref()
                        .map(|id| artwork::name(&self.scope, id)),
                    url: &item.stream.url,
                    headers: &item.stream.headers,
                }
            })
            .collect::<Vec<_>>();
        let payload = serde_json::to_string(&data).expect("serializable media items");
        let repeat = if one {
            1
        } else if all {
            2
        } else {
            0
        };
        let sent = call(|env, activity| {
            let text = env.new_string(payload)?;
            env.call_method(
                activity,
                "setQueue",
                "(Ljava/lang/String;JIIZ)V",
                &[
                    JValue::Object(&text),
                    JValue::Long(self.generation),
                    JValue::Int(start as i32),
                    JValue::Int(repeat),
                    JValue::Bool(preserve.into()),
                ],
            )?
            .v()
        });
        if sent.is_err() {
            self.pending.push(Event::Error(
                "Failed to load the Android playback queue".into(),
            ));
        }
    }

    fn command(&mut self, command: &str, value: i64) {
        if call(|env, activity| {
            let text = env.new_string(command)?;
            env.call_method(
                activity,
                "control",
                "(Ljava/lang/String;J)V",
                &[JValue::Object(&text), JValue::Long(value)],
            )?
            .v()
        })
        .is_err()
        {
            self.pending.push(Event::Error(
                "Android playback service is unavailable".into(),
            ));
        }
    }

    pub fn pause(&mut self) {
        self.command("pause", 0);
    }
    pub fn resume(&mut self) {
        self.command("play", 0);
    }
    pub fn seek(&mut self, millis: i64) {
        self.command("seek", millis);
    }
    pub fn volume(&mut self, value: f32) {
        self.command("volume", (value * 1000.0).round() as i64);
    }
    pub fn set_speed(&mut self, speed: f32) {
        self.command("speed", (speed * 1000.0).round() as i64);
    }
    pub fn sleep(&mut self, seconds: Option<u64>) {
        let millis = seconds.map_or(-1, |s| {
            i64::try_from(s).unwrap_or(i64::MAX).saturating_mul(1000)
        });
        self.command("sleep", millis);
    }
    pub fn stop(&mut self) {
        *self = Self {
            scope: std::mem::take(&mut self.scope),
            ..Self::default()
        };
        self.command("stop", 0);
    }

    pub fn poll(&mut self) -> Status {
        let mut status = Status {
            events: std::mem::take(&mut self.pending),
            ..Status::default()
        };
        if self.generation == 0 {
            return status;
        }
        let Ok([generation, index, playing, position, duration, ended, error]) =
            call(|env, activity| {
                let array =
                    JLongArray::from(env.call_method(activity, "playback", "()[J", &[])?.l()?);
                let mut values = [0; 7];
                env.get_long_array_region(&array, 0, &mut values)?;
                Ok(values)
            })
        else {
            return status;
        };
        if generation != self.generation {
            return status;
        }
        if index >= 0 && self.index != index as usize {
            self.index = index as usize;
            status.events.push(Event::Selected(self.index));
        }
        let revision = REVISION.load(Ordering::Acquire);
        if self.art_revision != revision {
            self.art_revision = revision;
            self.command("artwork", self.generation);
        }
        if ended != 0 && !self.ended {
            status.events.push(Event::Ended);
        }
        self.ended = ended != 0;
        if error != 0 && self.error != error {
            status
                .events
                .push(Event::Error(format!("Media3 playback error {error}")));
        }
        self.error = error;
        status.playing = playing != 0;
        status.position = position.max(0) as f64 / 1000.0;
        status.duration = duration.max(0) as f64 / 1000.0;
        status
    }
}
