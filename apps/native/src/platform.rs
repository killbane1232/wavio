#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Network {
    Unknown,
    Offline,
    Wifi,
    Cellular,
    Ethernet,
}
impl Network {
    pub fn wifi(self) -> bool {
        matches!(self, Self::Wifi | Self::Ethernet)
    }
    pub fn cellular(self) -> bool {
        self == Self::Cellular
    }
    pub fn online(self) -> bool {
        self.wifi() || self.cellular()
    }
}

/// The browser handles release notes and macOS archives only.
fn is_release_url(url: &str) -> bool {
    let prefix = format!(
        "https://github.com/{}/releases/",
        crate::release::REPOSITORY
    );
    let Some(path) = url.strip_prefix(&prefix) else {
        return false;
    };
    let component = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
    };
    let mut parts = path.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("tag"), Some(tag), None, None) => component(tag),
        (Some("download"), Some(tag), Some(file), None) => {
            component(tag) && component(file) && file.ends_with("-macos-arm64.zip")
        }
        _ => false,
    }
}

pub fn open_url(url: &str) -> bool {
    if !is_release_url(url) {
        return false;
    }
    #[cfg(target_os = "android")]
    {
        droid::open_release(url)
    }
    #[cfg(target_os = "macos")]
    {
        mac::open_system_url(url)
    }
    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    {
        false
    }
}

#[cfg(target_os = "android")]
pub use droid::*;
#[cfg(target_os = "android")]
mod droid {
    use super::*;
    use crate::audio::android::call;
    use jni::objects::{JString, JValue};
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicI32, Ordering},
    };
    static LAST: AtomicI32 = AtomicI32::new(-1);
    // Keep the connection type current while winit is paused. Never use an
    // Activity reference from a worker, or wait on the UI to enforce Wi-Fi only.
    extern "system" fn changed(_: jni::JNIEnv, _: jni::objects::JObject, state: jni::sys::jint) {
        LAST.store(state, Ordering::Relaxed);
    }
    pub fn monitor() {
        LAST.store(-1, Ordering::Relaxed);
        let _ = call(|env, act| {
            let class = env.get_object_class(act)?;
            env.register_native_methods(
                class,
                &[jni::NativeMethod {
                    name: "networkChanged".into(),
                    sig: "(I)V".into(),
                    fn_ptr: changed as *mut std::ffi::c_void,
                }],
            )?;
            env.call_method(act, "monitorNetwork", "()V", &[])?.v()
        });
    }
    pub fn internet_available() -> bool {
        LAST.load(Ordering::Relaxed) > 10
    }
    pub fn network() -> Network {
        match LAST.load(Ordering::Relaxed) {
            0 => Network::Offline,
            1 | 11 => Network::Wifi,
            2 | 12 => Network::Cellular,
            3 | 13 => Network::Ethernet,
            _ => Network::Unknown,
        }
    }
    pub fn download_dirs() -> Vec<PathBuf> {
        let paths = call(|env, act| {
            let value = env
                .call_method(act, "downloadDirs", "()Ljava/lang/String;", &[])?
                .l()?;
            Ok(String::from(env.get_string(&JString::from(value))?))
        })
        .unwrap_or_default();
        paths.lines().map(PathBuf::from).collect()
    }
    pub fn update_directory() -> Option<PathBuf> {
        let path = call(|env, act| {
            let value = env
                .call_method(act, "updateDirectory", "()Ljava/lang/String;", &[])?
                .l()?;
            Ok(String::from(env.get_string(&JString::from(value))?))
        })
        .ok()?;
        let path = PathBuf::from(path);
        path.is_absolute().then_some(path)
    }
    pub fn install_update(code: u32) -> bool {
        call(|env, act| {
            env.call_method(act, "installUpdate", "(I)Z", &[JValue::Int(code as i32)])?
                .z()
        })
        .unwrap_or(false)
    }
    pub fn poll_update_install() -> i32 {
        call(|env, act| env.call_method(act, "pollUpdateInstall", "()I", &[])?.i()).unwrap_or(-1)
    }
    pub fn awake(on: bool) {
        let _ = call(|env, act| {
            env.call_method(act, "keepScreen", "(Z)V", &[JValue::Bool(on.into())])?
                .v()
        });
    }
    pub fn tap() {
        let _ = call(|env, act| env.call_method(act, "tapFeedback", "()V", &[])?.v());
    }
    pub(super) fn open_release(url: &str) -> bool {
        call(|env, act| {
            let url = env.new_string(url)?;
            env.call_method(
                act,
                "openRelease",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&url)],
            )?
            .z()
        })
        .unwrap_or(false)
    }
    pub fn set_buttons(left: &str, right: &str) {
        let _ = call(|env, act| {
            let l = env.new_string(left)?;
            let r = env.new_string(right)?;
            env.call_method(
                act,
                "buttons",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&l), JValue::Object(&r)],
            )?
            .v()
        });
    }
    pub fn next_action() -> Option<String> {
        call(|env, act| {
            let value = env
                .call_method(act, "pollAction", "()Ljava/lang/String;", &[])?
                .l()?;
            if value.is_null() {
                return Ok(None);
            }
            Ok(Some(String::from(env.get_string(&JString::from(value))?)))
        })
        .ok()
        .flatten()
    }
}
#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use block2::{DynBlock, RcBlock};
    use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::{NSString, NSURL};
    use std::{
        cell::RefCell,
        ffi::c_void,
        sync::{
            Once,
            atomic::{AtomicU8, Ordering},
        },
    };
    type Handle = *mut c_void;
    pub(crate) fn open_system_url(value: &str) -> bool {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(value)) else {
            return false;
        };
        unsafe {
            let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
            let opened: objc2::runtime::Bool = msg_send![&*workspace, openURL: &*url];
            opened.as_bool()
        }
    }
    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> Handle;
        fn nw_path_monitor_set_queue(m: Handle, queue: Handle);
        fn nw_path_monitor_set_update_handler(m: Handle, callback: &DynBlock<dyn Fn(Handle)>);
        fn nw_path_monitor_start(m: Handle);
        fn nw_path_get_status(path: Handle) -> i32;
        fn nw_path_uses_interface_type(path: Handle, kind: i32) -> bool;
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> Handle;
    }
    pub fn network() -> Network {
        static TYPE: AtomicU8 = AtomicU8::new(4);
        static INIT: Once = Once::new();
        // One process-wide monitor. Network.framework copies the update block,
        // which touches no UI state.
        INIT.call_once(|| unsafe {
            let handler = RcBlock::new(|p: Handle| {
                let ty = if nw_path_get_status(p) != 1 {
                    0
                } else if nw_path_uses_interface_type(p, 2) {
                    2
                } else if nw_path_uses_interface_type(p, 1) {
                    1
                } else if nw_path_uses_interface_type(p, 3) {
                    3
                } else {
                    4
                };
                TYPE.store(ty, Ordering::Relaxed);
            });
            let m = nw_path_monitor_create();
            if !m.is_null() {
                nw_path_monitor_set_queue(m, dispatch_get_global_queue(0, 0));
                nw_path_monitor_set_update_handler(m, &handler);
                nw_path_monitor_start(m);
            }
        });
        match TYPE.load(Ordering::Relaxed) {
            0 => Network::Offline,
            1 => Network::Wifi,
            2 => Network::Cellular,
            3 => Network::Ethernet,
            _ => Network::Unknown,
        }
    }
    thread_local! { static DISPLAY:RefCell<Option<Retained<AnyObject>>>=const {RefCell::new(None)}; }
    pub fn awake(on: bool) {
        DISPLAY.with_borrow_mut(|token| unsafe {
            let info: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo];
            if on && token.is_none() {
                let reason = NSString::from_str("Rustio lyrics");
                // NSActivityIdleDisplaySleepDisabled
                *token =
                    msg_send![&*info, beginActivityWithOptions: (1usize << 40), reason: &*reason];
            } else if !on && let Some(t) = token.take() {
                let _: () = msg_send![&*info,endActivity:&*t];
            }
        });
    }
    pub fn tap() {
        #[cfg(not(test))]
        unsafe {
            let device: Retained<AnyObject> =
                msg_send![class!(NSHapticFeedbackManager), defaultPerformer];
            let _: () = msg_send![&*device,performFeedbackPattern: 1isize, performanceTime: 0usize];
        }
    }
}
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub fn network() -> Network {
    Network::Unknown
}
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub fn tap() {}
#[cfg(not(any(target_os = "android", target_os = "macos")))]
pub fn awake(_: bool) {}

#[cfg(not(target_os = "android"))]
pub fn internet_available() -> bool {
    network().online()
}

#[cfg(not(target_os = "android"))]
pub fn update_directory() -> Option<std::path::PathBuf> {
    None
}
#[cfg(not(target_os = "android"))]
pub fn install_update(_: u32) -> bool {
    false
}
#[cfg(not(target_os = "android"))]
pub fn poll_update_install() -> i32 {
    -1
}

#[test]
fn release_links_are_scoped_to_the_configured_github_repository() {
    let base = format!("https://github.com/{}/releases", crate::release::REPOSITORY);
    assert!(is_release_url(&format!("{base}/tag/v1.2.3")));
    assert!(is_release_url(&format!(
        "{base}/download/v1.2.3/Rustio-1.2.3-macos-arm64.zip"
    )));
    assert!(!is_release_url(
        "https://github.com/other/project/releases/tag/v1.2.3"
    ));
    for path in [
        "tag/..",
        "tag/%2e%2e",
        "tag/v1#foo",
        "download/v1/",
        "download/v1.2.3/Rustio-1.2.3-android.apk",
        "download/v1/../../a",
    ] {
        assert!(!is_release_url(&format!("{base}/{path}")));
    }
    for fake in [
        "http://github.com",
        "https://github.com.evil",
        "https://github.com@evil",
    ] {
        assert!(!is_release_url(&format!(
            "{}/tag/v1.2.3",
            base.replace("https://github.com", fake)
        )));
    }
}
