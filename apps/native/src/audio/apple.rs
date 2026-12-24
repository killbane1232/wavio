use super::{Event, Items, Status, equalization};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{Encode, Encoding, class, msg_send};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSObjectProtocol, NSString, NSURL};
use std::ptr::NonNull;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

pub fn select_output() -> bool {
    crate::platform::open_system_url("x-apple.systempreferences:com.apple.preference.sound?output")
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVPlayerItemDidPlayToEndTimeNotification: &'static NSString;
}

// CoreMedia's CMTime is an anonymous C structure, including for Objective-C dispatch.
#[derive(Clone, Copy)]
#[repr(C)]
struct Time {
    value: i64,
    scale: i32,
    flags: u32,
    epoch: i64,
}

unsafe impl Encode for Time {
    const ENCODING: Encoding = Encoding::Struct(
        "?",
        &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
    );
}

impl Time {
    fn seconds(self) -> f64 {
        if self.flags & 0x1d == 1 && self.scale > 0 {
            (self.value as f64 / self.scale as f64).max(0.0)
        } else {
            0.0
        }
    }
}

struct Player {
    player: Retained<AnyObject>,
    item: Retained<AnyObject>,
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    ended: Arc<AtomicBool>,
}

impl Player {
    fn new(url: &str) -> Option<Self> {
        let path = NSString::from_str(url);
        let source = if url.starts_with('/') {
            NSURL::fileURLWithPath(&path)
        } else {
            NSURL::URLWithString(&path)?
        };
        let ended = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&ended);
        let block = RcBlock::new(move |_: NonNull<NSNotification>| {
            flag.store(true, Ordering::Release);
        });
        unsafe {
            let item: Retained<AnyObject> =
                msg_send![class!(AVPlayerItem), playerItemWithURL: &*source];
            let player: Retained<AnyObject> =
                msg_send![class!(AVPlayer), playerWithPlayerItem: &*item];
            let observer = NSNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(AVPlayerItemDidPlayToEndTimeNotification),
                    Some(&item),
                    None,
                    &block,
                );
            Some(Self {
                player,
                item,
                observer,
                ended,
            })
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            NSNotificationCenter::defaultCenter().removeObserver(self.observer.as_ref());
            let _: () = msg_send![&*self.player, pause];
        }
    }
}

#[derive(Default)]
pub(super) struct Engine {
    items: Items,
    index: usize,
    repeat_one: bool,
    repeat_all: bool,
    current: Option<Player>,
    events: Vec<Event>,
    finished: bool,
    speed: Option<f32>,
    timer: Option<Instant>,
    equalizer: equalization::Equalizer,
    needs_tap: bool,
}

impl Engine {
    pub fn queue(
        &mut self,
        items: Items,
        start: usize,
        repeat_one: bool,
        repeat_all: bool,
        preserve: bool,
    ) {
        let same = self
            .items
            .get(self.index)
            .is_some_and(|item| item.track.id == items[start].track.id);
        self.items = items;
        self.index = start;
        self.repeat_one = repeat_one;
        self.repeat_all = repeat_all;
        if !preserve || !same {
            self.events.clear();
            self.load();
        }
    }

    fn load(&mut self) {
        self.finished = false;
        self.current = None;
        let stream = &self.items[self.index].stream;
        if !stream.headers.is_empty() {
            self.events.push(Event::Error(
                "AVPlayer does not support custom request headers".into(),
            ));
            return;
        }
        self.needs_tap = true;
        self.current = Player::new(&stream.url);
        if self.current.is_none() {
            self.events.push(Event::Error("Invalid media URL".into()));
            return;
        }
        self.volume(self.items[self.index].volume);
        self.resume();
    }

    pub fn volume(&self, volume: f32) {
        if let Some(current) = &self.current {
            unsafe {
                let _: () = msg_send![&*current.player, setVolume: volume];
            }
        }
    }

    pub fn set_eq(&mut self, db: [i8; 5]) {
        self.equalizer.set(db);
    }

    pub fn seek(&mut self, millis: i64) {
        if let Some(current) = &self.current {
            self.finished = false;
            current.ended.store(false, Ordering::Release);
            let time = Time {
                value: millis,
                scale: 1000,
                flags: 1,
                epoch: 0,
            };
            unsafe {
                let _: () = msg_send![&*current.player, seekToTime: time];
            }
        }
    }

    pub fn pause(&self) {
        if let Some(current) = &self.current {
            unsafe {
                let _: () = msg_send![&*current.player, pause];
            }
        }
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = Some(speed);
        if let Some(current) = &self.current {
            unsafe {
                let rate: f32 = msg_send![&*current.player, rate];
                if rate > 0.0 {
                    let _: () = msg_send![&*current.player, setRate: speed];
                }
            }
        }
    }

    pub fn sleep(&mut self, seconds: Option<u64>) {
        self.timer = seconds.and_then(|s| Instant::now().checked_add(Duration::from_secs(s)));
    }

    pub fn resume(&mut self) {
        if self.finished {
            self.seek(0);
        }
        if let Some(current) = &self.current {
            unsafe {
                let _: () = msg_send![&*current.player, setRate: self.speed.unwrap_or(1.0)];
            }
        }
    }

    pub fn stop(&mut self) {
        *self = Self {
            speed: self.speed,
            ..Self::default()
        };
    }

    fn advance(&mut self) {
        if self.repeat_one {
            self.seek(0);
            self.resume();
        } else if self.index + 1 < self.items.len() || self.repeat_all {
            self.index = (self.index + 1) % self.items.len();
            self.events.push(Event::Selected(self.index));
            self.load();
        } else {
            self.finished = true;
            self.events.push(Event::Ended);
        }
    }

    pub fn poll(&mut self) -> Status {
        if self
            .current
            .as_ref()
            .is_some_and(|p| p.ended.swap(false, Ordering::AcqRel))
        {
            self.advance();
        }
        if self.timer.is_some_and(|due| Instant::now() >= due) {
            self.timer = None;
            self.pause();
        }
        let mut status = Status {
            events: std::mem::take(&mut self.events),
            ..Status::default()
        };
        if let Some(current) = &self.current {
            unsafe {
                let state: isize = msg_send![&*current.item, status];
                if state == 1 && self.needs_tap && self.equalizer.active() {
                    self.needs_tap = false;
                    self.equalizer.attach(&current.item);
                }
                if state == 2 {
                    self.current = None;
                    status
                        .events
                        .push(Event::Error("AVPlayer could not open this track".into()));
                    return status;
                }
                let rate: f32 = msg_send![&*current.player, rate];
                let position: Time = msg_send![&*current.player, currentTime];
                let duration: Time = msg_send![&*current.item, duration];
                status.playing = rate > 0.0;
                status.position = position.seconds();
                status.duration = duration.seconds();
            }
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indefinite_and_invalid_times_are_not_seekable() {
        let mut time = Time {
            value: 180,
            scale: 60,
            flags: 1,
            epoch: 0,
        };
        assert_eq!(time.seconds(), 3.0);
        time.flags = 17;
        assert_eq!(time.seconds(), 0.0);
        time.flags = 0;
        assert_eq!(time.seconds(), 0.0);
    }

    #[test]
    fn avplayer_time_abi_matches_the_sdk() {
        unsafe {
            let player: Retained<AnyObject> = msg_send![class!(AVPlayer), new];
            let current: Time = msg_send![&*player, currentTime];
            assert_eq!(current.seconds(), 0.0);
        }
    }
}
