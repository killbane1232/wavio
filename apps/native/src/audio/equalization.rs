//! AVPlayer decodes the stream. An AVAudioMix tap filters the decoded PCM in
//! place. The render callback never locks, allocates, or calls Objective-C.
use crate::sound::BANDS;
use objc2::{Encoding, RefEncode, class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::NSString;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default, Clone)]
pub(super) struct Equalizer(Arc<AtomicU64>);

impl Equalizer {
    pub fn set(&self, db: [i8; 5]) {
        let mut bytes = [0; 8];
        for (byte, level) in bytes.iter_mut().zip(db) {
            *byte = level.clamp(-12, 12) as u8;
        }
        self.0.store(u64::from_ne_bytes(bytes), Ordering::Release);
    }

    pub fn active(&self) -> bool {
        self.0.load(Ordering::Acquire) != 0
    }

    pub fn attach(&self, item: &AnyObject) {
        unsafe {
            // Access already loaded player tracks only, avoiding synchronous
            // AVURLAsset loading on the UI thread.
            let tracks: Retained<AnyObject> = msg_send![item, tracks];
            let count: usize = msg_send![&*tracks, count];
            for index in 0..count {
                let track: Retained<AnyObject> = msg_send![&*tracks, objectAtIndex: index];
                let asset: Option<Retained<AnyObject>> = msg_send![&*track, assetTrack];
                let Some(asset) = asset else {
                    continue;
                };
                let media: Retained<NSString> = msg_send![&*asset, mediaType];
                if *media != *AVMediaTypeAudio {
                    continue;
                }
                let params: Retained<AnyObject> = msg_send![
                    class!(AVMutableAudioMixInputParameters), audioMixInputParametersWithTrack: &*asset
                ];
                if !self.install(&params) {
                    return;
                }
                let inputs: Retained<AnyObject> =
                    msg_send![class!(NSArray), arrayWithObject: &*params];
                let mix: Retained<AnyObject> = msg_send![class!(AVMutableAudioMix), audioMix];
                let _: () = msg_send![&*mix, setInputParameters: &*inputs];
                let _: () = msg_send![item, setAudioMix: &*mix];
                return;
            }
        }
    }

    // MTAudioProcessingTapCreate calls init synchronously. It copies the
    // callbacks and the tap then owns an independent Arc to the settings.
    unsafe fn install(&self, params: &AnyObject) -> bool {
        let callbacks = Callbacks {
            version: 0,
            info: std::ptr::from_ref(self).cast(),
            init,
            finalize,
            prepare,
            unprepare: None,
            process,
        };
        let mut tap = null();
        unsafe {
            if MTAudioProcessingTapCreate(null(), &callbacks, 1, &mut tap) != 0 || tap.is_null() {
                return false;
            }
            let _: () = msg_send![params, setAudioTapProcessor: tap];
            CFRelease(tap);
        }
        true
    }
}

#[repr(C)]
struct Tap {
    _opaque: [u8; 0],
}

unsafe impl RefEncode for Tap {
    const ENCODING_REF: Encoding =
        Encoding::Pointer(&Encoding::Struct("opaqueMTAudioProcessingTap", &[]));
}

// MediaToolbox uses #pragma pack(push,4), including on arm64.
#[repr(C, packed(4))]
struct Callbacks {
    version: i32,
    info: *const c_void,
    init: unsafe extern "C" fn(*const Tap, *const c_void, *mut *mut c_void),
    finalize: unsafe extern "C" fn(*const Tap),
    prepare: unsafe extern "C" fn(*const Tap, isize, *const Format),
    unprepare: Option<unsafe extern "C" fn(*const Tap)>,
    process: unsafe extern "C" fn(*const Tap, isize, u32, *mut List, *mut isize, *mut u32),
}

#[repr(C)]
struct Format {
    rate: f64,
    id: u32,
    flags: u32,
    packet_bytes: u32,
    frames: u32,
    frame_bytes: u32,
    channels: u32,
    bits: u32,
    reserved: u32,
}

#[repr(C)]
struct Buffer {
    channels: u32,
    bytes: u32,
    data: *mut f32,
}
#[repr(C)]
struct List {
    count: u32,
    buffers: [Buffer; 1],
}

#[link(name = "MediaToolbox", kind = "framework")]
unsafe extern "C" {
    fn MTAudioProcessingTapCreate(
        allocator: *const c_void,
        cb: *const Callbacks,
        flags: u32,
        tap: *mut *const Tap,
    ) -> i32;
    fn MTAudioProcessingTapGetStorage(tap: *const Tap) -> *mut c_void;
    fn MTAudioProcessingTapGetSourceAudio(
        tap: *const Tap,
        frames: isize,
        list: *mut List,
        flags: *mut u32,
        range: *mut c_void,
        delivered: *mut isize,
    ) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(tap: *const Tap);
}
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

// Five peaking biquads, with a separate pair of delays for each channel.
#[derive(Clone, Copy, Default)]
struct Band {
    b0: f32,
    b1: f32,
    b2: f32,
    a2: f32,
}

impl Band {
    fn new(rate: f32, hz: u32, db: i8) -> Self {
        if db == 0 || hz as f32 >= rate * 0.5 {
            return Self {
                b0: 1.,
                ..Default::default()
            };
        }
        let amplitude = 10_f32.powf(db as f32 / 40.);
        let (sin, cos) = (std::f32::consts::TAU * hz as f32 / rate).sin_cos();
        let alpha = sin / (2. * 0.85);
        let a0 = 1. + alpha / amplitude;
        Self {
            b0: (1. + alpha * amplitude) / a0,
            b1: -2. * cos / a0,
            b2: (1. - alpha * amplitude) / a0,
            a2: (1. - alpha / amplitude) / a0,
        }
    }
}

const CHANNELS: usize = 8;
#[derive(Default)]
struct Processor {
    controls: Equalizer,
    rate: f32,
    current: u64,
    bands: [Band; 5],
    delays: [[[f32; 2]; 5]; CHANNELS],
}

impl Processor {
    fn update(&mut self, discontinuity: bool) -> bool {
        let current = self.controls.0.load(Ordering::Acquire);
        if discontinuity || current != self.current {
            self.current = current;
            self.delays = Default::default();
            self.bands = std::array::from_fn(|i| {
                Band::new(self.rate, BANDS[i], current.to_ne_bytes()[i] as i8)
            });
        }
        current != 0
    }

    fn filter(&mut self, channel: usize, mut x: f32) -> f32 {
        for (b, [d1, d2]) in self.bands.iter().zip(&mut self.delays[channel]) {
            let y = b.b0 * x + *d1;
            *d1 = b.b1 * (x - y) + *d2;
            *d2 = b.b2 * x - b.a2 * y;
            x = y;
        }
        x.clamp(-1., 1.)
    }
}

unsafe extern "C" fn init(_: *const Tap, eq: *const c_void, out: *mut *mut c_void) {
    unsafe {
        *out = Box::into_raw(Box::new(Processor {
            controls: (*eq.cast::<Equalizer>()).clone(),
            ..Default::default()
        }))
        .cast();
    }
}

unsafe extern "C" fn finalize(tap: *const Tap) {
    unsafe {
        drop(Box::from_raw(
            MTAudioProcessingTapGetStorage(tap).cast::<Processor>(),
        ));
    }
}

unsafe extern "C" fn prepare(tap: *const Tap, _: isize, format: *const Format) {
    unsafe {
        let f = &*format;
        let p = &mut *MTAudioProcessingTapGetStorage(tap).cast::<Processor>();
        let channels = if f.flags & (1 << 5) != 0 {
            1
        } else {
            f.channels
        };
        // AVPlayer supplies native Float32 PCM (interleaved or planar). Pass
        // unsupported formats through untouched.
        p.rate = if f.id == u32::from_be_bytes(*b"lpcm")
            && f.flags & 3 == 1
            && f.bits == 32
            && f.channels <= CHANNELS as u32
            && f.frame_bytes == channels * 4
        {
            f.rate as f32
        } else {
            0.
        };
        p.update(true);
    }
}

unsafe extern "C" fn process(
    tap: *const Tap,
    frames: isize,
    _: u32,
    list: *mut List,
    out: *mut isize,
    flags: *mut u32,
) {
    // All buffers belong to the audio engine and are only borrowed for this callback.
    unsafe {
        *out = 0;
        if MTAudioProcessingTapGetSourceAudio(tap, frames, list, flags, null_mut(), out) != 0 {
            *out = 0;
            return;
        }
        let p = &mut *MTAudioProcessingTapGetStorage(tap).cast::<Processor>();
        if *out <= 0 || p.rate <= 0. || !p.update(*flags & (1 << 8) != 0) {
            return;
        }
        let count = (*list).count as usize;
        if count > CHANNELS {
            return;
        }
        let buffers = std::slice::from_raw_parts_mut(
            std::ptr::addr_of_mut!((*list).buffers).cast::<Buffer>(),
            count,
        );
        let mut base = 0;
        for buf in buffers {
            let n = buf.channels as usize;
            if n == 0 || base + n > CHANNELS || buf.data.is_null() {
                return;
            }
            let len = (*out as usize)
                .saturating_mul(n)
                .min(buf.bytes as usize / 4);
            for (i, s) in std::slice::from_raw_parts_mut(buf.data, len)
                .iter_mut()
                .enumerate()
            {
                *s = p.filter(base + i % n, *s);
            }
            base += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tap_lifetime_and_callback_layout_match_the_sdk() {
        assert_eq!(size_of::<Callbacks>(), 4 + 6 * size_of::<usize>());
        let eq = Equalizer::default();
        let params: Retained<AnyObject> = unsafe {
            msg_send![
                class!(AVMutableAudioMixInputParameters),
                audioMixInputParameters
            ]
        };
        assert!(unsafe { eq.install(&params) });
        assert_eq!(Arc::strong_count(&eq.0), 2);
    }
    #[test]
    fn peaking_filter_keeps_channels_independent_and_resets() {
        let mut p = Processor {
            rate: 48000.,
            ..Default::default()
        };
        p.controls.set([0, 0, -12, 0, 0]);
        assert!(p.update(false));
        assert!(p.filter(0, 0.5) < 0.5);
        assert_eq!(p.filter(1, 0.), 0.);
        assert_ne!(p.filter(0, 0.), 0.);
        assert!(p.update(true));
        assert_eq!(p.filter(0, 0.), 0.);
        p.controls.set([0; 5]);
        assert!(!p.update(false));
    }
}
