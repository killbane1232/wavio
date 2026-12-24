use super::scan::Entry;
use crate::backend::Stream;
use base64::{Engine, engine::general_purpose::STANDARD};
use lofty::{
    file::{FileType, TaggedFile},
    probe::Probe,
};
use percent_encoding::percent_decode_str;
use reqwest::{
    Method, StatusCode,
    blocking::{Client, RequestBuilder},
    header::{AUTHORIZATION, CONTENT_RANGE, RANGE},
    redirect::Policy,
};
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path};
use std::time::Duration;
use url::Url;

#[derive(Clone)]
pub(super) struct WebDav {
    root: Url,
    auth: Option<String>,
    client: Client,
}

impl fmt::Debug for WebDav {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebDav").finish_non_exhaustive()
    }
}

impl WebDav {
    pub fn new(url: &str, user: &str, password: &str) -> Result<Self, String> {
        let mut root = Url::parse(url.trim()).map_err(|e| e.to_string())?;
        if !matches!(root.scheme(), "http" | "https")
            || !root.has_host()
            || !root.username().is_empty()
            || root.password().is_some()
            || root.query().is_some()
            || root.fragment().is_some()
        {
            return Err("Invalid WebDAV address".into());
        }
        if !root.path().ends_with('/') {
            root.path_segments_mut()
                .map_err(|_| "Invalid WebDAV address")?
                .push("");
        }
        let auth = (!user.is_empty() || !password.is_empty())
            .then(|| format!("Basic {}", STANDARD.encode(format!("{user}:{password}"))));
        let client = Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(Policy::none())
            .build()
            .map_err(|e| e.without_url().to_string())?;
        Ok(Self { root, auth, client })
    }

    pub fn scope(&self, user: &str) -> String {
        format!("webdav:{}\0{user}", self.root)
    }

    fn location(&self, path: &Path, directory: bool) -> Option<Url> {
        let mut url = self.root.clone();
        let mut segments = url.path_segments_mut().ok()?;
        segments.pop_if_empty();
        for part in path.components() {
            let Component::Normal(segment) = part else {
                return None;
            };
            segments.push(segment.to_str()?);
        }
        if directory {
            segments.push("");
        }
        drop(segments);
        Some(url)
    }

    pub fn stream(&self, path: &Path) -> Option<Stream> {
        Some(Stream {
            url: self.location(path, false)?.into(),
            headers: self
                .auth
                .iter()
                .map(|value| ("Authorization".into(), value.clone()))
                .collect(),
        })
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let mut builder = self.client.request(method, url);
        if let Some(auth) = &self.auth {
            builder = builder.header(AUTHORIZATION, auth);
        }
        builder
    }

    pub fn list(&self, dir: &Path) -> Result<Vec<Entry>, String> {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let url = self.location(dir, true).ok_or("Invalid folder")?;
        let method = Method::from_bytes(b"PROPFIND").unwrap();
        let response = self
            .request(method, url.clone())
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(concat!(
                r#"<propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/>"#,
                "<getetag/><getlastmodified/></prop></propfind>"
            ))
            .send()
            .map_err(|e| e.without_url().to_string())?;
        if !dir.as_os_str().is_empty()
            && matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
            )
        {
            return Ok(Vec::new());
        }
        if response.status() != StatusCode::MULTI_STATUS {
            return Err(format!("WebDAV (HTTP {})", response.status()));
        }
        let mut body = String::new();
        response
            .take(LIMIT + 1)
            .read_to_string(&mut body)
            .map_err(|e| e.to_string())?;
        if body.len() as u64 > LIMIT {
            return Err("WebDAV folder listing too large".into());
        }
        parse_listing(&body, &url, dir)
    }

    pub fn read(&self, path: &Path, limit: u64) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let response = self
            .request(Method::GET, self.location(path, false)?)
            .send()
            .ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        response.take(limit + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 <= limit).then_some(bytes)
    }

    pub fn tagged(&self, path: &Path, size: u64) -> Option<TaggedFile> {
        let url = self.location(path, false)?;
        let ty = FileType::from_ext(path.extension()?.to_str()?)?;
        let length = if size == 0 {
            let response = self.request(Method::HEAD, url.clone()).send().ok()?;
            if response.status() != StatusCode::OK {
                return None;
            }
            response
                .headers()
                .get("content-length")?
                .to_str()
                .ok()?
                .parse()
                .ok()?
        } else {
            size
        };
        let reader = RangeReader {
            share: self,
            url,
            length,
            position: 0,
            block: Vec::new(),
            start: 0,
            remaining: 32,
        };
        Probe::with_file_type(reader, ty).read().ok()
    }
}

fn parse_listing(body: &str, folder: &Url, dir: &Path) -> Result<Vec<Entry>, String> {
    let options = roxmltree::ParsingOptions {
        nodes_limit: 500_000,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(body, options).map_err(|e| e.to_string())?;
    if doc.root_element().tag_name().name() != "multistatus" {
        return Err("Invalid WebDAV listing".into());
    }
    let parent = percent_decode_str(folder.path())
        .decode_utf8()
        .map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for response in doc
        .root_element()
        .children()
        .filter(|n| n.tag_name().name() == "response")
    {
        let Some(href) = response
            .children()
            .find(|n| n.tag_name().name() == "href")
            .and_then(|n| n.text())
        else {
            continue;
        };
        let Ok(url) = folder.join(href.trim()) else {
            continue;
        };
        if url.origin() != folder.origin() || !url.username().is_empty() || url.password().is_some()
        {
            continue;
        }
        let Ok(path) = percent_decode_str(url.path()).decode_utf8() else {
            continue;
        };
        let Some(name) = path.trim_end_matches('/').strip_prefix(parent.as_ref()) else {
            continue;
        };
        if matches!(name, "" | "." | "..") || name.contains(['/', '\\', '\0']) {
            continue;
        }
        let props = response
            .children()
            .filter(|n| n.tag_name().name() == "propstat")
            .filter(|node| {
                node.children()
                    .find(|n| n.tag_name().name() == "status")
                    .and_then(|n| n.text())
                    .is_none_or(|s| s.split_whitespace().nth(1) == Some("200"))
            })
            .flat_map(|node| node.descendants())
            .collect::<Vec<_>>();
        if props.is_empty() {
            continue;
        }
        let directory = props.iter().any(|n| n.tag_name().name() == "collection");
        let property = |name| {
            props
                .iter()
                .find(|n| n.tag_name().name() == name)
                .and_then(|n| n.text())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let size = property("getcontentlength")
            .and_then(|s| s.parse().ok())
            .unwrap_or_default();
        let revision = property("getetag")
            .or_else(|| property("getlastmodified"))
            .map(str::to_owned);
        entries.push(Entry {
            path: dir.join(name),
            directory,
            size,
            revision,
        });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries.dedup_by(|a, b| a.path == b.path);
    Ok(entries)
}

fn range_size(header: &str, start: u64, end: u64, length: u64) -> Option<u64> {
    let (interval, total) = header.strip_prefix("bytes ")?.split_once('/')?;
    let (first, last) = interval.split_once('-')?;
    let last = last.parse::<u64>().ok()?;
    if first.parse::<u64>().ok()? != start
        || !(start..=end).contains(&last)
        || (total != "*" && total.parse::<u64>().ok()? != length)
    {
        return None;
    }
    Some(last - start + 1)
}

// Lofty seeks to tags at either end of a file. Bound both range size and round trips per track.
struct RangeReader<'a> {
    share: &'a WebDav,
    url: Url,
    length: u64,
    position: u64,
    block: Vec<u8>,
    start: u64,
    remaining: u8,
}

impl Seek for RangeReader<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
        };
        self.position = target.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

impl Read for RangeReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.position >= self.length || buf.is_empty() {
            return Ok(0);
        }
        if self.position < self.start || self.position - self.start >= self.block.len() as u64 {
            self.remaining = self
                .remaining
                .checked_sub(1)
                .ok_or_else(|| io::Error::other("Tag read limit"))?;
            let start = self.position;
            let size = (buf.len() as u64)
                .clamp(128 * 1024, 1024 * 1024)
                .min(self.length - start);
            let end = start + size - 1;
            let response = self
                .share
                .request(Method::GET, self.url.clone())
                .header(RANGE, format!("bytes={start}-{end}"))
                .send()
                .map_err(|e| io::Error::other(e.without_url()))?;
            let expected = match response.status() {
                StatusCode::PARTIAL_CONTENT => response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|h| h.to_str().ok())
                    .and_then(|h| range_size(h, start, end, self.length)),
                StatusCode::OK if start == 0 => Some(size),
                _ => None,
            }
            .ok_or_else(|| io::Error::other("Invalid WebDAV range"))?;
            let mut block = vec![0; expected as usize];
            response.take(expected).read_exact(&mut block)?;
            self.block = block;
            self.start = start;
        }
        let offset = (self.position - self.start) as usize;
        let count = (&self.block[offset..]).read(buf)?;
        self.position += count as u64;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_only_accepts_direct_children_of_the_requested_share() {
        let xml = r#"<d:multistatus xmlns:d="DAV:">
            <d:response><d:href>/dav/My%20Music/</d:href><d:propstat><d:prop/></d:propstat></d:response>
            <d:response><d:href>https://nas.example/dav/My%20Music/Artist/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
            <d:response><d:href>/dav/My%20Music/One%20%26%20Two.mp3</d:href><d:propstat><d:prop><d:getcontentlength>50</d:getcontentlength><d:getetag>v1</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>
            <d:response><d:href>https://another.example/dav/My%20Music/a</d:href><d:propstat><d:prop/></d:propstat></d:response>
            <d:response><d:href>../../a</d:href><d:propstat><d:prop/></d:propstat></d:response>
            <d:response><d:href>child%2Ftrack.mp3</d:href><d:propstat><d:prop/></d:propstat></d:response>
            <d:response><d:href>bad</d:href><d:propstat><d:prop/><d:status>HTTP/1.1 404 Not Found</d:status></d:propstat></d:response>
        </d:multistatus>"#;
        let folder = Url::parse("https://nas.example/dav/My%20Music/").unwrap();
        let listing = parse_listing(xml, &folder, Path::new("My Music")).unwrap();
        assert_eq!(listing.len(), 2);
        assert!(listing[0].directory);
        assert_eq!(listing[1].size, 50);
        assert_eq!(listing[1].revision.as_deref(), Some("v1"));
        assert_eq!(listing[1].path, Path::new("My Music/One & Two.mp3"));
        assert!(parse_listing("<html/>", &folder, Path::new("")).is_err());
    }

    #[test]
    fn tag_reads_reject_misplaced_or_inconsistent_content_ranges() {
        assert_eq!(range_size("bytes 10-19/200", 10, 19, 200), Some(10));
        assert_eq!(range_size("bytes 10-14/*", 10, 19, 200), Some(5));
        for value in [
            "bytes 0-19/200",
            "bytes 10-9/200",
            "bytes 10-20/200",
            "bytes 10-19/201",
            "bytes 10-",
        ] {
            assert_eq!(range_size(value, 10, 19, 200), None);
        }
    }

    #[test]
    fn credentials_stay_out_of_urls_scopes_and_debug_output() {
        let dav = WebDav::new("https://nas.example/dav", "u", "s3cr3t").unwrap();
        let stream = dav.stream(Path::new("A/P #.flac")).unwrap();
        assert_eq!(stream.url, "https://nas.example/dav/A/P%20%23.flac");
        assert_eq!(stream.headers[0].0, "Authorization");
        assert!(!format!("{dav:?}").contains(&stream.headers[0].1));
        assert!(!dav.scope("u").contains("s3cr3t"));
        assert!(dav.stream(Path::new("/other")).is_none());
        assert!(dav.stream(Path::new("../private")).is_none());
        assert!(WebDav::new("https://u:pw@nas.example/", "", "").is_err());
        assert!(WebDav::new("file:///etc", "", "").is_err());
    }
}
