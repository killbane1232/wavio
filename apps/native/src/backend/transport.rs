use super::{Artist, Result, ServerType, Stream, mapping};
use reqwest::blocking::{Client as Http, RequestBuilder, Response};
use reqwest::{Method, redirect};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use url::Url;

pub const AUTH_ERROR: &str = "Invalid credentials";
pub(super) const FIELDS: &str = "Genres,UserData,ProductionYear,ChildCount,MediaSources";
const BAD_SERVER: &str = "Invalid server URL";
const BAD_RESPONSE: &str = "Invalid server response";

#[derive(Clone, Serialize, Deserialize)]
enum Credentials {
    Token {
        salt: String,
        token: String,
    },
    Legacy {
        #[serde(skip)]
        password: String,
    },
    ApiKey(String),
    Jellyfin {
        user: String,
        device: String,
        token: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Client {
    #[serde(serialize_with = "write_base", deserialize_with = "read_base")]
    base: Url,
    kind: ServerType,
    username: String,
    credentials: Credentials,
    #[serde(skip)]
    http: Arc<OnceLock<Result<Http>>>,
    #[serde(skip)]
    pub(super) sonic: Arc<OnceLock<bool>>,
}

fn base_url(input: &str) -> Result<Url> {
    let input = input.trim();
    let value = if input.contains("://") {
        input.to_owned()
    } else {
        format!("https://{input}")
    };
    let url = Url::parse(value.trim_end_matches('/')).map_err(|_| BAD_SERVER)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(BAD_SERVER.into());
    }
    Ok(url)
}

fn write_base<S: Serializer>(url: &Url, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(url.as_str())
}

fn read_base<'de, D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Url, D::Error> {
    base_url(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "Connection timed out"
    } else {
        "Cannot reach server"
    }
    .into()
}

pub(super) fn checked_response(request: RequestBuilder) -> Result<Response> {
    let response = crate::transport::send(request).map_err(network_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP {}", status.as_u16()));
    }
    Ok(response)
}

pub(super) fn read_limited(response: Response, max_bytes: u64) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    response
        .take(max_bytes + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| BAD_RESPONSE)?;
    if buffer.len() as u64 > max_bytes {
        return Err("Server response too large".into());
    }
    Ok(buffer)
}

pub(super) fn http_client() -> Result<Http> {
    Http::builder()
        .user_agent(format!("Rustio/{}", crate::release::VERSION))
        .timeout(Duration::from_secs(15))
        .redirect(redirect::Policy::none())
        .build()
        .map_err(network_error)
}

pub(super) fn request_json(request: RequestBuilder) -> Result<Value> {
    #[cfg(test)]
    if super::tests::active() {
        return super::tests::request(request);
    }
    let body = read_limited(checked_response(request)?, 64 * 1024 * 1024)?;
    if body.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&body).map_err(|_| BAD_RESPONSE.into())
}

fn subsonic_envelope(mut value: Value) -> Result<Value> {
    let envelope = value.get_mut("subsonic-response").ok_or(BAD_RESPONSE)?;
    if envelope["status"] == "ok" {
        return Ok(envelope.take());
    }
    match envelope["error"]["code"].as_i64() {
        Some(40 | 44) => Err(AUTH_ERROR.into()),
        Some(code) => Err(format!("Subsonic {code}")),
        None => Err(BAD_RESPONSE.into()),
    }
}

impl Client {
    pub fn login(kind: ServerType, url: &str, username: &str, password: &str) -> Result<Self> {
        let username = username.trim();
        if username.is_empty() {
            return Err(AUTH_ERROR.into());
        }
        let base = base_url(url)?;
        let nonce = format!("{:032x}", rand::random::<u128>());
        let credentials = if kind == ServerType::Jellyfin {
            Credentials::Jellyfin {
                user: String::new(),
                device: nonce,
                token: String::new(),
            }
        } else {
            let token = format!("{:x}", md5::compute(format!("{password}{nonce}")));
            Credentials::Token { salt: nonce, token }
        };
        let mut client = Self {
            base,
            kind,
            username: username.to_owned(),
            credentials,
            http: Arc::default(),
            sonic: Arc::default(),
        };
        if kind == ServerType::Jellyfin {
            let data = client.jelly_send(
                Method::POST,
                &["Users", "AuthenticateByName"],
                &[],
                Some(json!({"Username":username,"Pw":password})),
            )?;
            if let Credentials::Jellyfin { user, token, .. } = &mut client.credentials {
                *user = mapping::text(&data["User"]["Id"]);
                *token = mapping::text(&data["AccessToken"]);
                if user.is_empty() || token.is_empty() || token.contains(['"', '\r', '\n']) {
                    return Err(BAD_RESPONSE.into());
                }
            }
        } else if let Err(message) = client.ping() {
            if !matches!(message.as_str(), "Subsonic 41" | "Subsonic 42") {
                return Err(message);
            }
            use std::fmt::Write;
            let mut encoded = String::from("enc:");
            for byte in password.as_bytes() {
                write!(encoded, "{byte:02x}").expect("writing to a String");
            }
            client.credentials = Credentials::Legacy { password: encoded };
            client.ping()?;
        }
        Ok(client)
    }

    pub fn login_api_key(kind: ServerType, url: &str, key: &str) -> Result<Self> {
        let key = key.trim();
        if kind == ServerType::Jellyfin || key.is_empty() {
            return Err(AUTH_ERROR.into());
        }
        let mut client = Self {
            base: base_url(url)?,
            kind,
            username: String::new(),
            credentials: Credentials::ApiKey(key.to_owned()),
            http: Arc::default(),
            sonic: Arc::default(),
        };
        let mut extensions = client.endpoint(&["rest", "getOpenSubsonicExtensions"]);
        extensions.query_pairs_mut().extend_pairs([
            ("v", "1.16.1"),
            ("c", "Rustio"),
            ("f", "json"),
        ]);
        if let Ok(data) = request_json(client.http()?.get(extensions)).and_then(subsonic_envelope)
            && let Some(supported) = data["openSubsonicExtensions"].as_array()
            && !supported
                .iter()
                .any(|entry| entry["name"] == "apiKeyAuthentication")
        {
            return Err("Server does not support API keys".into());
        }
        client.ping()?;
        let info = client.sub("tokenInfo", &[])?;
        client.username = mapping::text(&info["tokenInfo"]["username"])
            .trim()
            .to_owned();
        if client.username.is_empty() {
            return Err(BAD_RESPONSE.into());
        }
        Ok(client)
    }

    pub fn ping(&self) -> Result<()> {
        if self.kind == ServerType::Jellyfin {
            let info = self.jelly_get(&["System", "Info"], &[])?;
            if !info.is_object() {
                return Err(BAD_RESPONSE.into());
            }
        } else {
            self.sub("ping", &[])?;
        }
        Ok(())
    }

    pub fn can_persist(&self) -> bool {
        !matches!(self.credentials, Credentials::Legacy { .. })
    }

    pub fn kind(&self) -> ServerType {
        self.kind
    }
    pub fn username(&self) -> &str {
        &self.username
    }
    pub fn url(&self) -> &str {
        self.base.as_str().trim_end_matches('/')
    }

    pub fn scope(&self) -> String {
        let mut key = Sha256::new();
        key.update(self.url());
        key.update([0]);
        key.update(&self.username);
        format!("{:x}", key.finalize())
    }

    pub(super) fn user_id(&self) -> &str {
        match &self.credentials {
            Credentials::Jellyfin { user, .. } => user,
            _ => "",
        }
    }

    fn http(&self) -> Result<&Http> {
        self.http
            .get_or_init(http_client)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn endpoint(&self, parts: &[&str]) -> Url {
        let mut url = self.base.clone();
        let mut path = url.path_segments_mut().expect("HTTP base URL");
        path.pop_if_empty();
        for part in parts {
            // Url silently drops dot segments. Never turn an invalid item id into a parent route.
            path.push(if matches!(*part, "" | "." | "..") {
                "_invalid_"
            } else {
                part
            });
        }
        drop(path);
        url
    }

    fn sub_url(&self, name: &str, params: &[(&str, &str)]) -> Url {
        let mut url = self.endpoint(&["rest", name]);
        let mut query = url.query_pairs_mut();
        query.extend_pairs([("v", "1.16.1"), ("c", "Rustio"), ("f", "json")]);
        match &self.credentials {
            Credentials::Token { salt, token } => {
                query
                    .append_pair("u", &self.username)
                    .append_pair("t", token)
                    .append_pair("s", salt);
            }
            Credentials::Legacy { password } => {
                query
                    .append_pair("u", &self.username)
                    .append_pair("p", password);
            }
            Credentials::ApiKey(key) => {
                query.append_pair("apiKey", key);
            }
            Credentials::Jellyfin { .. } => {}
        }
        query.extend_pairs(params.iter().copied());
        drop(query);
        url
    }

    pub(super) fn sub(&self, name: &str, params: &[(&str, &str)]) -> Result<Value> {
        self.sub_request(Method::GET, name, params)
    }

    pub(super) fn sub_request(
        &self,
        method: Method,
        name: &str,
        params: &[(&str, &str)],
    ) -> Result<Value> {
        if matches!(&self.credentials, Credentials::Legacy { password } if password.is_empty()) {
            return Err(AUTH_ERROR.into());
        }
        let url = self.sub_url(name, params);
        subsonic_envelope(request_json(self.http()?.request(method, url))?)
    }

    pub(super) fn sub_post_form(&self, name: &str, body: &[(&str, &str)]) -> Result<Value> {
        if matches!(&self.credentials, Credentials::Legacy { password } if password.is_empty()) {
            return Err(AUTH_ERROR.into());
        }
        let request = self.http()?.post(self.sub_url(name, &[])).form(body);
        subsonic_envelope(request_json(request)?)
    }

    fn jelly_header(&self) -> Result<String> {
        let Credentials::Jellyfin { device, token, .. } = &self.credentials else {
            return Err(AUTH_ERROR.into());
        };
        let mut header = format!(
            r#"MediaBrowser Client="Rustio", Device="Rustio", DeviceId="{device}", Version="{}""#,
            crate::release::VERSION
        );
        if !token.is_empty() {
            header.push_str(&format!(r#", Token="{token}""#));
        }
        Ok(header)
    }

    pub(super) fn jelly_send(
        &self,
        method: Method,
        path: &[&str],
        params: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value> {
        if path.iter().any(|part| matches!(*part, "" | "." | "..")) {
            return Err("Invalid media ID".into());
        }
        let mut request = self
            .http()?
            .request(method, self.endpoint(path))
            .header(reqwest::header::AUTHORIZATION, self.jelly_header()?)
            .query(params);
        if let Some(value) = body {
            request = request.json(&value);
        }
        request_json(request).map_err(|error| {
            if error == "HTTP 401" {
                AUTH_ERROR.to_owned()
            } else {
                error
            }
        })
    }

    pub(super) fn jelly_get(&self, path: &[&str], params: &[(&str, &str)]) -> Result<Value> {
        self.jelly_send(Method::GET, path, params, None)
    }

    fn jelly_query<T>(
        &self,
        path: &[&str],
        kind: &str,
        params: &[(&str, &str)],
        map: fn(&Value) -> Option<T>,
    ) -> Result<Vec<T>> {
        let mut query = vec![
            ("UserId", self.user_id()),
            ("Recursive", "true"),
            ("IncludeItemTypes", kind),
            ("Fields", FIELDS),
        ];
        query.extend_from_slice(params);
        let response = self.jelly_get(path, &query)?;
        Ok(mapping::jelly_list(&response)?
            .iter()
            .filter_map(map)
            .collect())
    }

    pub(super) fn jelly_items<T>(
        &self,
        kind: &str,
        params: &[(&str, &str)],
        map: fn(&Value) -> Option<T>,
    ) -> Result<Vec<T>> {
        self.jelly_query(&["Items"], kind, params, map)
    }

    pub(super) fn jelly_artists(
        &self,
        path: &[&str],
        params: &[(&str, &str)],
    ) -> Result<Vec<Artist>> {
        self.jelly_query(path, "Audio,MusicAlbum", params, mapping::jelly_artist)
    }

    fn jelly_media(&self, parts: &[&str]) -> Url {
        let mut url = self.endpoint(parts);
        if let Credentials::Jellyfin { token, device, .. } = &self.credentials {
            url.query_pairs_mut()
                .append_pair("ApiKey", token)
                .append_pair("DeviceId", device)
                .append_pair("Client", "Rustio");
        }
        url
    }

    pub fn download_url(&self, id: &str) -> String {
        if self.kind == ServerType::Jellyfin {
            return self.jelly_media(&["Items", id, "Download"]).into();
        }
        self.sub_url("download", &[("id", id), ("format", "raw")])
            .into()
    }

    pub fn cover_url(&self, id: &str, size: u32) -> String {
        let size = size.to_string();
        if self.kind == ServerType::Jellyfin {
            let mut url = self.jelly_media(&["Items", id, "Images", "Primary"]);
            url.query_pairs_mut()
                .append_pair("maxHeight", &size)
                .append_pair("maxWidth", &size)
                .append_pair("quality", "90");
            return url.into();
        }
        self.sub_url("getCoverArt", &[("id", id), ("size", &size)])
            .into()
    }

    pub fn cover(&self, id: &str, size: u32) -> Result<Vec<u8>> {
        let response = checked_response(self.http()?.get(self.cover_url(id, size)))?;
        read_limited(response, 12 * 1024 * 1024)
    }

    pub fn stream(&self, id: &str) -> Stream {
        self.stream_with(id, "raw", None, 0)
    }

    pub fn stream_as(&self, id: &str, format: &str, bitrate: u32) -> Stream {
        if format == "raw" && bitrate == 0 {
            self.stream(id)
        } else {
            self.stream_with(id, format, Some(bitrate), 0)
        }
    }

    pub fn download_as(&self, id: &str, format: &str, bitrate: u32) -> Stream {
        if format == "raw" && bitrate == 0 {
            return Stream {
                url: self.download_url(id),
                headers: vec![],
            };
        }
        // A saved .aac file must contain ADTS audio, not the TS container used for live streams.
        let format = if self.kind == ServerType::Jellyfin && format == "aac" {
            "aac-adts"
        } else {
            format
        };
        self.stream_as(id, format, bitrate)
    }

    pub fn stream_with(
        &self,
        id: &str,
        format: &str,
        bitrate_kbps: Option<u32>,
        offset_seconds: u64,
    ) -> Stream {
        let cap = bitrate_kbps.filter(|&value| value > 0);
        let url = if self.kind == ServerType::Jellyfin {
            let (codec, transcode, containers) = match format {
                "mp3" => ("mp3", "mp3", "mp3"),
                "opus" => ("opus", "ogg", "opus,ogg"),
                "aac-adts" => ("aac", "aac", "aac"),
                "aac" => ("aac", "ts", "aac,m4a|aac"),
                "flac" => ("flac", "flac", "flac"),
                _ => ("aac", "ts", "mp3,aac,m4a|aac,m4a|alac,flac,ogg,opus,wav"),
            };
            let mut url = self.jelly_media(&["Audio", id, "universal"]);
            let mut params = url.query_pairs_mut();
            params
                .append_pair("UserId", self.user_id())
                .append_pair("Container", containers)
                .append_pair("AudioCodec", codec)
                .append_pair("TranscodingContainer", transcode);
            if let Some(value) = cap {
                let bps = (u64::from(value) * 1000).to_string();
                params
                    .append_pair("MaxStreamingBitrate", &bps)
                    .append_pair("AudioBitRate", &bps);
            }
            if offset_seconds > 0 {
                params.append_pair(
                    "StartTimeTicks",
                    &offset_seconds.saturating_mul(10_000_000).to_string(),
                );
            }
            drop(params);
            url
        } else {
            let mut url = self.sub_url("stream", &[("id", id)]);
            let mut params = url.query_pairs_mut();
            if format != "raw" || cap.is_none() {
                params.append_pair("format", format);
            }
            if let Some(value) = cap {
                params.append_pair("maxBitRate", &value.to_string());
            }
            if offset_seconds > 0 {
                params.append_pair("timeOffset", &offset_seconds.to_string());
            }
            drop(params);
            url
        };
        Stream {
            url: url.into(),
            headers: Vec::new(),
        }
    }
}
