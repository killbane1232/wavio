//! Android's document picker is polled on the UI thread. Only the application
//! content resolver and selected document or tree survive a background scan.
use crate::{audio::android::call, migration::Entry};
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Folder {
    vm: JavaVM,
    tree: GlobalRef,
}

pub fn choose() -> bool {
    choose_source(false)
}

pub fn choose_backup() -> bool {
    choose_source(true)
}

fn choose_source(backup: bool) -> bool {
    call(|env, activity| {
        env.call_method(
            activity,
            "chooseImportSource",
            "(Z)Z",
            &[JValue::Bool(backup.into())],
        )?
        .z()
    })
    .unwrap_or(false)
}

pub fn poll() -> Option<Result<Option<Folder>, String>> {
    call(|env, activity| {
        let result = env
            .call_method(activity, "pollImportFolder", "()Ljava/lang/Object;", &[])?
            .l()?;
        if result.is_null() {
            return Ok(None);
        }
        if env.is_instance_of(&result, "java/lang/String")? {
            let message: String = env.get_string(&JString::from(result))?.into();
            return Ok(Some(if message.is_empty() {
                Ok(None)
            } else {
                Err(message)
            }));
        }
        Ok(Some(Ok(Some(Folder {
            vm: env.get_java_vm()?,
            tree: env.new_global_ref(result)?,
        }))))
    })
    .unwrap_or_else(|error| Some(Err(error.to_string())))
}

// Bound JNI references per page and clear provider exceptions so the worker
// can still close the cursor or continue with another file after a failure.
fn frame<T>(
    env: &mut JNIEnv,
    f: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>,
) -> Result<T, String> {
    env.with_local_frame(8, f).map_err(|error| {
        let _ = env.exception_clear();
        error.to_string()
    })
}

impl Folder {
    pub fn list(&self, cancel: &AtomicBool) -> Result<Vec<Entry>, String> {
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let scan = frame(&mut env, |env| {
            let scan = env
                .call_method(self.tree.as_obj(), "scan", "()Ljava/lang/Object;", &[])?
                .l()?;
            env.new_global_ref(scan)
        })?;
        let entries = read_pages(&mut env, scan.as_obj(), cancel);
        frame(&mut env, |env| {
            env.call_method(scan.as_obj(), "close", "()V", &[])?.v()
        })?;
        entries
    }

    pub fn open(&self, key: &str) -> io::Result<File> {
        let mut env = self.vm.attach_current_thread().map_err(io::Error::other)?;
        let fd = frame(&mut env, |env| {
            let key = env.new_string(key)?;
            env.call_method(
                self.tree.as_obj(),
                "open",
                "(Ljava/lang/String;)I",
                &[JValue::Object(&key)],
            )?
            .i()
        })
        .map_err(io::Error::other)?;
        if fd < 0 {
            return Err(io::Error::other("Invalid Android document descriptor"));
        }
        // SAF opened this descriptor read-only. ParcelFileDescriptor.detachFd
        // transferred sole ownership to us, including for non-seekable streams.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

fn read_pages(env: &mut JNIEnv, scan: &JObject, cancel: &AtomicBool) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    while !cancel.load(Ordering::Relaxed) {
        let page = frame(env, |env| {
            let value = env
                .call_method(scan, "page", "()Ljava/lang/String;", &[])?
                .l()?;
            if value.is_null() {
                return Ok(None);
            }
            Ok(Some(String::from(env.get_string(&JString::from(value))?)))
        })?;
        let Some(page) = page else {
            return Ok(entries);
        };
        let rows: Vec<(String, PathBuf, Option<u64>)> =
            serde_json::from_str(&page).map_err(|e| e.to_string())?;
        entries.extend(
            rows.into_iter()
                .map(|(key, path, size)| Entry { key, path, size }),
        );
    }
    Err("Cancelled".into())
}
