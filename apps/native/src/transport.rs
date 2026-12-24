//! Accept same-origin HTTP/3 advertisements only. Mutating Subsonic endpoints
//! also use GET, so an automatic retry is limited to known read operations.
use reqwest::{
    Method, Version,
    blocking::{RequestBuilder, Response},
};
use std::{
    collections::HashMap,
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

// Separate ALPN configuration keeps HTTP/1.1 usable when QUIC is blocked.
static QUIC: LazyLock<Option<reqwest::blocking::Client>> = LazyLock::new(|| {
    reqwest::blocking::Client::builder()
        .http3_prior_knowledge()
        .user_agent(format!("Rustio/{}", crate::release::VERSION))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .http3_max_idle_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build()
        .ok()
});

static ENABLED: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Advertised,
    Active,
    Cooldown,
}
static ORIGINS: LazyLock<Mutex<HashMap<String, (Instant, Route)>>> =
    LazyLock::new(Default::default);

pub fn configure(enabled: bool) {
    #[cfg(target_os = "android")]
    let _ = crate::audio::android::call(|env, act| {
        env.call_method(
            act,
            "setHttp3",
            "(Z)V",
            &[jni::objects::JValue::Bool(enabled.into())],
        )?
        .v()
    });
    if ENABLED.swap(enabled, Ordering::Relaxed) != enabled {
        ORIGINS.lock().unwrap().clear();
    }
}

pub fn status(server: &str) -> Option<&'static str> {
    let url = url::Url::parse(server).ok()?;
    if url.scheme() != "https" {
        return Some("http3StatusCleartext");
    }
    let origins = ORIGINS.lock().unwrap();
    let (until, state) = origins.get(&url.origin().ascii_serialization())?;
    if *until < Instant::now() {
        return None;
    }
    match state {
        Route::Advertised => None,
        Route::Active => Some("http3StatusActive"),
        Route::Cooldown => Some("http3StatusInactive"),
    }
}
fn advertises(header: &str, port: u16) -> bool {
    header.split(',').any(|entry| {
        let mut parts = entry.trim().split(';');
        parts
            .next()
            .is_some_and(|p| p.trim() == format!("h3=\":{port}\""))
            && !parts.any(|p| p.trim() == "ma=0")
    })
}

fn read_only(url: &url::Url) -> bool {
    let name = url
        .path()
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".view");
    if url.path().contains("/rest/") {
        name.starts_with("get")
            || name.starts_with("search")
            || matches!(name, "stream" | "download" | "ping")
    } else {
        true
    }
}

pub fn send(request: RequestBuilder) -> reqwest::Result<Response> {
    if !ENABLED.load(Ordering::Relaxed) {
        return request.send();
    }
    let (client, request) = request.build_split();
    let request = request?;
    let url = request.url();
    if request.method() != Method::GET || url.scheme() != "https" || !read_only(url) {
        return client.execute(request);
    }
    let origin = url.origin().ascii_serialization();
    let port = url.port_or_known_default().unwrap_or(443);
    let known = {
        let mut origins = ORIGINS.lock().unwrap();
        origins.retain(|_, (until, _)| *until > Instant::now());
        origins.get(&origin).map(|p| p.1)
    };
    if matches!(known, Some(Route::Advertised | Route::Active))
        && let Some(h3) = QUIC.as_ref()
        && let Some(mut probe) = request.try_clone()
    {
        *probe.version_mut() = Version::HTTP_3;
        match h3.execute(probe) {
            Ok(response) => {
                if response.version() == Version::HTTP_3 {
                    ORIGINS.lock().unwrap().insert(
                        origin,
                        (Instant::now() + Duration::from_secs(600), Route::Active),
                    );
                }
                return Ok(response);
            }
            Err(_) => {
                ORIGINS.lock().unwrap().insert(
                    origin,
                    (Instant::now() + Duration::from_secs(300), Route::Cooldown),
                );
                return client.execute(request);
            }
        }
    }
    let response = client.execute(request)?;
    if known.is_none()
        && response
            .headers()
            .get_all("alt-svc")
            .iter()
            .any(|v| v.to_str().is_ok_and(|s| advertises(s, port)))
    {
        ORIGINS.lock().unwrap().insert(
            origin,
            (Instant::now() + Duration::from_secs(600), Route::Advertised),
        );
    }
    Ok(response)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reuse_advertised_same_origin_and_safe_requests() {
        assert!(advertises(r#"h3=":443"; ma=4000, h2=":443""#, 443));
        assert!(!advertises(r#"h3="a.example:443""#, 443));
        assert!(!advertises(r#"h3=":443"; ma=0"#, 443));
        for (path, ok) in [
            ("stream", true),
            ("getArtist.view", true),
            ("star", false),
            ("savePlayQueue.view", false),
            ("scrobble", false),
        ] {
            assert_eq!(
                read_only(
                    &url::Url::parse(&format!("https://example.test/sub/rest/{path}")).unwrap()
                ),
                ok
            );
        }
    }
}
