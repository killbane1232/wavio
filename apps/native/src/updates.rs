//! Release lookup uses a separate public client. Library credentials, server
//! headers and media redirects never participate in a GitHub request.
mod download;

use crate::{
    app::{Rustio, Sheet},
    release::{self, Asset, Manifest, REPOSITORY, VERSION},
    worker::Group,
};
use reqwest::{blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

const ONE_DAY: u64 = 24 * 60 * 60;
const RETRY_DELAY: u64 = 60 * 60;
const METADATA_LIMIT: u64 = 1024 * 1024;
const MANIFEST: &str = "rustio-release.json";
const SIGNATURE: &str = "rustio-release.json.sig";

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Preferences {
    pub automatic: bool,
    next_check: u64,
}

impl Preferences {
    fn due(&self, now: u64) -> bool {
        self.automatic && (now >= self.next_check || self.next_check - now > ONE_DAY)
    }
}

#[derive(Default)]
pub struct State {
    pub checking: bool,
    pub result: Option<Result<Option<Available>, Problem>>,
    pub install: Install,
    announce: bool,
}

#[derive(Default)]
pub enum Install {
    #[default]
    Idle,
    Downloading(Arc<AtomicU8>),
    Installing,
    Failed(InstallError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    Download,
    Unverified,
    Permission,
    Installer,
}

impl Install {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Downloading(_) | Self::Installing)
    }
}

impl State {
    pub fn available(&self) -> Option<&Available> {
        self.result.as_ref()?.as_ref().ok()?.as_ref()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    Unreachable,
    Missing,
    Unverified,
}

#[derive(Debug)]
pub struct Available {
    pub version: String,
    pub tag: String,
    pub notes: String,
    pub file: Option<Asset>,
}

impl Available {
    pub fn details_url(&self) -> String {
        format!("https://github.com/{REPOSITORY}/releases/tag/{}", self.tag)
    }

    pub fn download_url(&self) -> Option<String> {
        Some(asset_url(&self.tag, &self.file.as_ref()?.name))
    }
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<GitHubAsset>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

fn asset_url(tag: &str, name: &str) -> String {
    format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{name}")
}

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "api.github.com"
                    | "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}

fn get(client: &Client, url: &str, limit: u64) -> Result<Vec<u8>, Problem> {
    let response = client.get(url).send().map_err(|_| Problem::Unreachable)?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(Problem::Missing);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(Problem::Unreachable);
    }
    if response.content_length().is_some_and(|size| size > limit) {
        return Err(Problem::Unverified);
    }
    let mut bytes = vec![];
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Problem::Unreachable)?;
    if bytes.len() as u64 > limit {
        return Err(Problem::Unverified);
    }
    Ok(bytes)
}

fn github_client(timeout: Duration) -> Result<Client, Problem> {
    Client::builder()
        .user_agent(format!("Rustio/{VERSION}"))
        .https_only(true)
        .referer(false)
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|_| Problem::Unreachable)
}

fn platform_suffix() -> Option<&'static str> {
    if cfg!(target_os = "android") {
        // Only the release application ID can be upgraded with a signed APK.
        crate::platform::update_directory().map(|_| "android.apk")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("macos-arm64.zip")
    } else {
        None
    }
}

fn check_for(installed: &str, suffix: Option<&str>) -> Result<Option<Available>, Problem> {
    let client = github_client(Duration::from_secs(15))?;
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases/latest");
    let metadata = get(&client, &url, METADATA_LIMIT)?;
    let latest = serde_json::from_slice(&metadata).map_err(|_| Problem::Unverified)?;
    evaluate(latest, installed, suffix, |tag| {
        let read = |asset, limit| {
            get(&client, &asset_url(tag, asset), limit).map_err(|e| {
                if e == Problem::Missing {
                    Problem::Unverified
                } else {
                    e
                }
            })
        };
        let signed = read(MANIFEST, 64 * 1024)?;
        let signature = read(SIGNATURE, 1024)?;
        release::verify(&signed, &signature).map_err(|_| Problem::Unverified)
    })
}

/// The API selects the tag. Only a signed manifest for that exact tag,
/// repository and artifact may produce an update action. Construct URLs
/// locally rather than following fields supplied by release notes.
fn evaluate(
    latest: GitHubRelease,
    installed: &str,
    suffix: Option<&str>,
    signed_manifest: impl FnOnce(&str) -> Result<Manifest, Problem>,
) -> Result<Option<Available>, Problem> {
    let tag = &latest.tag_name;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    let code = |s: &str| release::version_code(s).ok_or(Problem::Unverified);
    if latest.draft || latest.prerelease {
        return Err(Problem::Unverified);
    }
    if code(version)? <= code(installed)? {
        return Ok(None);
    }
    let manifest = signed_manifest(tag)?;
    if manifest.version != version || manifest.tag != *tag || manifest.repository != REPOSITORY {
        return Err(Problem::Unverified);
    }
    let file = if let Some(s) = suffix {
        let name = format!("Rustio-{version}-{s}");
        let mut signed = manifest.assets.into_iter().filter(|a| a.name == name);
        let mut published = latest.assets.iter().filter(|a| a.name == name);
        let Some(expected) = signed.next() else {
            // An Android-only release has no macOS update. A macOS file
            // listed by GitHub without a matching signature is still invalid.
            if suffix == Some("macos-arm64.zip") && published.next().is_none() {
                return Ok(None);
            }
            return Err(Problem::Unverified);
        };
        let actual = published.next().ok_or(Problem::Unverified)?;
        if signed.next().is_some()
            || published.next().is_some()
            || actual.state != "uploaded"
            || expected.size == 0
            || actual.size != expected.size
            || actual.digest.as_deref() != Some(&format!("sha256:{}", expected.sha256))
        {
            return Err(Problem::Unverified);
        }
        Some(expected)
    } else {
        None
    };
    // Render notes as bounded plain text. A URL in the body is never actionable.
    let notes = latest
        .body
        .unwrap_or_default()
        .trim()
        .chars()
        .take(2000)
        .filter(|&ch| {
            ch == '\n'
                || !ch.is_control()
                    && !matches!(ch, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect();
    Ok(Some(Available {
        version: version.into(),
        tag: latest.tag_name,
        notes,
        file,
    }))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Rustio {
    pub fn download_update(&mut self) {
        if self.updates.checking || self.updates.install.busy() {
            return;
        }
        let Some(release) = self.updates.available() else {
            return;
        };
        let Some(asset) = release.file.clone() else {
            return;
        };
        let Some(code) = release::version_code(&release.version) else {
            return;
        };
        if asset.name != format!("Rustio-{}-android.apk", release.version) {
            return;
        }
        let Some(dir) = crate::platform::update_directory() else {
            self.updates.install = Install::Failed(InstallError::Installer);
            return;
        };
        let url = asset_url(&release.tag, &asset.name);
        let progress = Arc::new(AtomicU8::new(0));
        let token = Arc::downgrade(&progress);
        let worker = token.clone();
        self.updates.install = Install::Downloading(progress);
        self.jobs.run(
            Group::Transfers,
            move || {
                download::apk(&dir, code, &asset, &url, |percent| {
                    let progress = worker.upgrade().ok_or(InstallError::Download)?;
                    progress.store(percent, Ordering::Relaxed);
                    Ok(())
                })
            },
            move |app, result| {
                if token.upgrade().is_none() {
                    return;
                }
                app.updates.install = if !matches!(app.nav.sheet, Some(Sheet::UpdateAvailable)) {
                    Install::Idle
                } else {
                    match result {
                        Err(error) => Install::Failed(error),
                        Ok(()) if crate::platform::install_update(code) => Install::Installing,
                        Ok(()) => Install::Failed(InstallError::Installer),
                    }
                };
            },
        );
    }

    pub fn update_tick(&mut self) {
        if self.catalog.is_none() {
            return;
        }
        match self.updates.install {
            Install::Downloading(_) if !matches!(self.nav.sheet, Some(Sheet::UpdateAvailable)) => {
                self.updates.install = Install::Idle;
            }
            Install::Installing => {
                self.updates.install = match crate::platform::poll_update_install() {
                    0 => Install::Installing,
                    1 => Install::Idle,
                    -2 => Install::Failed(InstallError::Permission),
                    _ => Install::Failed(InstallError::Installer),
                };
            }
            _ => {}
        }
        if self.updates.announce
            && self.nav.sheet.is_none()
            && !egui::Popup::is_any_open(&self.ctx)
            && !self.ctx.wants_keyboard_input()
        {
            self.updates.announce = false;
            self.nav.open(Sheet::UpdateAvailable);
        }
        if self.prefs.updates.due(now()) {
            self.check_updates(false);
        }
    }

    pub fn check_updates(&mut self, manual: bool) {
        if self.updates.checking || self.updates.install.busy() {
            return;
        }
        self.updates.install = Install::Idle;
        self.updates.checking = true;
        let suffix = platform_suffix();
        self.jobs.run(
            Group::Browse,
            move || check_for(VERSION, suffix),
            move |app, result| {
                app.updates.checking = false;
                app.prefs.updates.next_check = now()
                    + if result.is_err() {
                        RETRY_DELAY
                    } else {
                        ONE_DAY
                    };
                app.updates.announce =
                    matches!(result, Ok(Some(_))) && (manual || app.prefs.updates.automatic);
                app.updates.result = Some(result);
                app.save_prefs();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::Asset;
    use serde_json::json;

    const ANDROID: &str = "android.apk";
    const MAC: &str = "macos-arm64.zip";

    #[test]
    #[ignore = "downloads the latest public Android release into a temporary directory"]
    fn download_published_apk() {
        let release = check_for("0.0.1", Some(ANDROID)).unwrap().unwrap();
        let asset = release.file.as_ref().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let code = release::version_code(&release.version).unwrap();
        download::apk(
            dir.path(),
            code,
            asset,
            &release.download_url().unwrap(),
            |_| Ok(()),
        )
        .unwrap();
        let path = dir.path().join(format!("update-{code}.apk"));
        assert_eq!(path.metadata().unwrap().len(), asset.size);
        eprintln!("Verified {} ({} bytes)", asset.name, asset.size);
    }

    fn metadata(tag: &str) -> GitHubRelease {
        let assets = [ANDROID, MAC].map(|suffix| {
            json!({
                "name": format!("Rustio-1.10.0-{suffix}"),
                "state": "uploaded",
                "size": 20,
                "digest": format!("sha256:{}", "a".repeat(64)),
                "browser_download_url": "https://example.invalid/ignore"
            })
        });
        serde_json::from_value(json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "html_url": "https://example.invalid/ignore",
            "body": "News\r\n\u{202e}notes",
            "assets": assets
        }))
        .unwrap()
    }

    fn manifest(tag: &str) -> Manifest {
        Manifest {
            repository: REPOSITORY.into(),
            version: "1.10.0".into(),
            tag: tag.into(),
            assets: [ANDROID, MAC]
                .map(|suffix| Asset {
                    name: format!("Rustio-1.10.0-{suffix}"),
                    size: 20,
                    sha256: "a".repeat(64),
                })
                .into(),
        }
    }

    #[test]
    fn only_a_newer_stable_tag_triggers_manifest_download() {
        let unexpected = |_: &str| panic!("unexpected fetch");
        for tag in ["v1.6.0", "1.9.999"] {
            assert!(
                evaluate(metadata(tag), "1.9.999", Some(ANDROID), unexpected)
                    .unwrap()
                    .is_none()
            );
        }
        let mut draft = metadata("1.10.0");
        draft.draft = true;
        let mut preview = metadata("1.10.0");
        preview.prerelease = true;
        for data in [
            draft,
            preview,
            metadata("v1.10.0-rc"),
            metadata("vv1.10.0"),
            metadata("1.10.0/../file"),
        ] {
            assert_eq!(
                evaluate(data, "1.9.999", Some(ANDROID), unexpected).unwrap_err(),
                Problem::Unverified
            );
        }
    }

    #[test]
    fn signed_manifest_selects_platform_asset_and_generated_links() {
        for (tag, suffix) in [("1.10.0", ANDROID), ("v1.10.0", MAC)] {
            let release = evaluate(metadata(tag), "1.9.999", Some(suffix), |t| {
                assert_eq!(tag, t);
                Ok(manifest(t))
            })
            .unwrap()
            .unwrap();
            assert_eq!(release.notes, "News\nnotes");
            let file = release.file.as_ref().unwrap();
            assert_eq!(file.size, 20);
            assert_eq!(file.sha256, "a".repeat(64));
            assert_eq!(
                release.details_url(),
                format!("https://github.com/{REPOSITORY}/releases/tag/{tag}")
            );
            assert_eq!(
                release.download_url().unwrap(),
                format!(
                    "https://github.com/{REPOSITORY}/releases/download/{tag}/Rustio-1.10.0-{suffix}"
                )
            );
        }
        let unsupported = evaluate(metadata("1.10.0"), "1.9.999", None, |t| Ok(manifest(t)))
            .unwrap()
            .unwrap();
        assert_eq!(unsupported.download_url(), None);
    }

    #[test]
    fn apk_only_release_updates_android_and_skips_macos() {
        let tag = "v1.10.0";
        let check = |suffix, signed_mac: bool, published_mac: bool| {
            let mut signed = manifest(tag);
            let mut published = metadata(tag);
            if !signed_mac {
                signed.assets.pop();
            }
            if !published_mac {
                published.assets.pop();
            }
            evaluate(published, "1.6.0", Some(suffix), |_| Ok(signed))
        };
        assert!(check(ANDROID, false, false).unwrap().is_some());
        assert!(check(MAC, false, false).unwrap().is_none());
        assert_eq!(check(MAC, true, false).unwrap_err(), Problem::Unverified);
        assert_eq!(check(MAC, false, true).unwrap_err(), Problem::Unverified);
    }

    #[test]
    fn invalid_signature_or_mismatched_metadata_never_offers_a_download() {
        let tag = "v1.10.0";
        let attempt =
            |data, signed| evaluate(data, "1.6.0", Some(ANDROID), |_| signed).unwrap_err();
        assert_eq!(
            attempt(metadata(tag), Err(Problem::Unverified)),
            Problem::Unverified
        );
        assert_eq!(
            attempt(metadata(tag), Ok(manifest("1.10.0"))),
            Problem::Unverified
        );
        let mut other = manifest(tag);
        other.repository = "other/repo".into();
        assert_eq!(attempt(metadata(tag), Ok(other)), Problem::Unverified);
        for case in 0..6 {
            let mut data = metadata(tag);
            match case {
                0 => data.assets[0].digest = None,
                1 => data.assets[0].digest = Some(format!("sha256:{}", "b".repeat(64))),
                2 => data.assets[0].size += 1,
                3 => data.assets[0].state = "starter".into(),
                4 => data.assets.clear(),
                _ => data.assets.push(metadata(tag).assets.remove(0)),
            }
            assert_eq!(attempt(data, Ok(manifest(tag))), Problem::Unverified);
        }
    }

    #[test]
    fn redirects_stay_on_github_https_hosts() {
        let valid = |url| allowed(&Url::parse(url).unwrap());
        assert!(valid(
            "https://release-assets.githubusercontent.com/download?sig=test"
        ));
        for url in [
            "https://github.com.example.com",
            "https://example.com@github.com/",
            "https://github.com:1234/",
            "http://github.com/",
            "https://raw.githubusercontent.com/",
        ] {
            assert!(!valid(url));
        }
    }

    #[test]
    fn automatic_checks_are_opt_in_and_throttled_across_restarts() {
        let mut prefs: Preferences = serde_json::from_str("{}").unwrap();
        let today = 100 * ONE_DAY;
        assert!(!prefs.due(today));
        prefs.automatic = true;
        assert!(prefs.due(today));
        prefs.next_check = today + ONE_DAY;
        let saved = serde_json::to_string(&prefs).unwrap();
        let loaded: Preferences = serde_json::from_str(&saved).unwrap();
        assert!(!loaded.due(today));
        assert!(loaded.due(today + ONE_DAY));
        assert!(loaded.due(today - ONE_DAY)); // clock rolled back
    }

    #[test]
    fn notice_waits_for_login_and_does_not_replace_an_open_sheet() {
        let folder = tempfile::tempdir().unwrap();
        let mut app = Rustio::new(egui::Context::default(), folder.path().into(), "en");
        app.updates.result = Some(evaluate(
            metadata("1.10.0"),
            "1.9.999",
            Some(ANDROID),
            |tag| Ok(manifest(tag)),
        ));
        app.updates.announce = true;
        app.update_tick();
        assert!(app.nav.sheet.is_none());
        app.catalog = Some(crate::catalog::Catalog {
            client: None,
            files: crate::library::Library::new(folder.path(), "test"),
            tracks: Default::default(),
            downloads: Default::default(),
        });
        app.nav.open(Sheet::Profile);
        app.update_tick();
        assert!(matches!(app.nav.sheet, Some(Sheet::Profile)));
        app.nav.sheet = None;
        app.update_tick();
        assert!(matches!(app.nav.sheet, Some(Sheet::UpdateAvailable)));
        let progress = Arc::new(AtomicU8::new(25));
        let worker = Arc::downgrade(&progress);
        app.updates.install = Install::Downloading(progress);
        app.check_updates(true);
        assert!(!app.updates.checking);
        assert!(worker.upgrade().is_some());
        app.nav.sheet = None;
        app.update_tick();
        assert!(worker.upgrade().is_none());
        assert!(!app.updates.install.busy());
        assert!(app.nav.sheet.is_none());
    }
}
