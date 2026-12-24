use super::{Asset, InstallError, github_client};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

type Result<T> = std::result::Result<T, InstallError>;

pub(super) fn apk(
    dir: &Path,
    code: u32,
    asset: &Asset,
    url: &str,
    progress: impl FnMut(u8) -> Result<()>,
) -> Result<()> {
    stage(dir, code, asset, progress, || {
        let response = github_client(Duration::from_secs(600))
            .map_err(|_| InstallError::Download)?
            .get(url)
            .send()
            .map_err(|_| InstallError::Download)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(InstallError::Download);
        }
        if response
            .content_length()
            .is_some_and(|size| size != asset.size)
        {
            return Err(InstallError::Unverified);
        }
        Ok(response)
    })
}

fn stage<R: Read>(
    dir: &Path,
    code: u32,
    asset: &Asset,
    mut progress: impl FnMut(u8) -> Result<()>,
    fetch: impl FnOnce() -> Result<R>,
) -> Result<()> {
    progress(0)?;
    let target = dir.join(format!("update-{code}.apk"));
    // Permission denial or a cancelled install can leave a complete APK.
    // Revalidate it against the current signed manifest before every handoff.
    if let Ok(meta) = target.symlink_metadata() {
        if meta.is_file()
            && meta.len() == asset.size
            && let Ok(file) = File::open(&target)
            && checked_copy(file, io::sink(), asset, &mut progress).is_ok()
        {
            return progress(100);
        }
        progress(0)?;
        fs::remove_file(&target).map_err(|_| InstallError::Download)?;
    }
    fs::create_dir_all(dir).map_err(|_| InstallError::Download)?;
    let mut temp = tempfile::Builder::new()
        .prefix(&format!("update-{code}-"))
        .suffix(".part")
        .tempfile_in(dir)
        .map_err(|_| InstallError::Download)?;
    checked_copy(fetch()?, &mut temp, asset, &mut progress)?;
    temp.as_file()
        .sync_all()
        .map_err(|_| InstallError::Download)?;
    progress(100)?;
    temp.persist(&target).map_err(|_| InstallError::Download)?;
    Ok(())
}

fn checked_copy(
    mut input: impl Read,
    mut output: impl Write,
    asset: &Asset,
    progress: &mut impl FnMut(u8) -> Result<()>,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut total = 0u64;
    loop {
        let count = input
            .read(&mut buffer)
            .map_err(|_| InstallError::Download)?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > asset.size {
            return Err(InstallError::Unverified);
        }
        let bytes = &buffer[..count];
        output
            .write_all(bytes)
            .map_err(|_| InstallError::Download)?;
        hash.update(bytes);
        progress((total.saturating_mul(100) / asset.size).min(99) as u8)?;
    }
    if total == 0 || total != asset.size || format!("{:x}", hash.finalize()) != asset.sha256 {
        return Err(InstallError::Unverified);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(bytes: &[u8]) -> Asset {
        Asset {
            name: "Rustio-1.10.0-android.apk".into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(bytes)),
        }
    }

    #[test]
    fn stages_only_verified_bytes_and_rechecks_before_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-1010000.apk");
        let bytes = vec![37; 131072];
        let signed = asset(&bytes);
        let mut progress = Vec::new();
        stage(
            dir.path(),
            1010000,
            &signed,
            |percent| {
                assert!(!path.exists());
                progress.push(percent);
                Ok(())
            },
            || Ok(bytes.as_slice()),
        )
        .unwrap();
        assert_eq!(progress, [0, 50, 99, 100]);
        assert_eq!(fs::read(&path).unwrap(), bytes);
        stage(
            dir.path(),
            1010000,
            &signed,
            |_| Ok(()),
            || -> Result<&[u8]> { panic!("a verified cached APK should not be downloaded again") },
        )
        .unwrap();
        fs::write(&path, vec![0; bytes.len()]).unwrap();
        stage(
            dir.path(),
            1010000,
            &signed,
            |_| Ok(()),
            || Ok(bytes.as_slice()),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn invalid_bodies_leave_no_apk_or_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let signed = asset(b"good");
        for body in ["", "goo", "good!", "evil"] {
            let result = stage(
                dir.path(),
                1010000,
                &signed,
                |percent| {
                    assert!(percent < 100);
                    Ok(())
                },
                || Ok(body.as_bytes()),
            );
            assert_eq!(result, Err(InstallError::Unverified));
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
    }

    #[test]
    fn cancellation_and_network_failure_remove_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = vec![42; 131072];
        let signed = asset(&bytes);
        let cancel = |percent| {
            if percent == 0 {
                Ok(())
            } else {
                Err(InstallError::Download)
            }
        };
        assert!(
            stage(
                dir.path(),
                1010000,
                &signed,
                cancel,
                || Ok(bytes.as_slice())
            )
            .is_err()
        );
        assert!(
            stage(
                dir.path(),
                1010000,
                &signed,
                |_| Ok(()),
                || Err::<&[u8], _>(InstallError::Download)
            )
            .is_err()
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
