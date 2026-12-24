use super::mapping::web_url;
use super::transport::{checked_response, read_limited};
use super::{Episode, Podcast, Result, Track};
use roxmltree::{Document, Node};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::Duration;

const INVALID: &str = "Invalid podcast feed";

fn child<'a, 'input>(node: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
}

fn text<'a>(node: Node<'a, '_>, tag: &str) -> Option<&'a str> {
    child(node, tag)?
        .text()
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn artwork(node: Node<'_, '_>) -> Option<String> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "image")
        .find_map(|img| {
            img.attribute("href")
                .or_else(|| text(img, "url"))
                .and_then(web_url)
        })
}

fn duration(input: &str) -> Option<u64> {
    let parts: Vec<_> = input.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    parts.into_iter().try_fold(0u64, |sum, part| {
        sum.checked_mul(60)?.checked_add(part.parse().ok()?)
    })
}

fn parse_feed(id: &str, xml: &str) -> Result<(Podcast, Vec<Episode>)> {
    let doc = Document::parse(xml).map_err(|_| INVALID)?;
    let root = doc.root_element();
    let channel = match root.tag_name().name() {
        "rss" => child(root, "channel").ok_or(INVALID)?,
        "channel" => root,
        _ => return Err(INVALID.into()),
    };
    let show = Podcast {
        id: id.to_owned(),
        title: text(channel, "title").unwrap_or(id).to_owned(),
        description: text(channel, "description")
            .or_else(|| text(channel, "summary"))
            .unwrap_or_default()
            .into(),
        author: text(channel, "author")
            .or_else(|| text(child(channel, "owner")?, "name"))
            .or_else(|| text(channel, "managingEditor"))
            .unwrap_or_default()
            .into(),
        cover: artwork(channel),
    };
    let mut seen = HashSet::new();
    let episodes = channel
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "item")
        .filter_map(|item| {
            let url = web_url(child(item, "enclosure")?.attribute("url")?)?;
            let guid = text(item, "guid").unwrap_or(&url);
            let fingerprint = Sha256::digest(format!("{id}\0{guid}"));
            if !seen.insert(fingerprint) {
                return None;
            }
            Some(Episode {
                track: Track {
                    id: format!("rss:{fingerprint:x}"),
                    title: text(item, "title").unwrap_or(&show.title).to_owned(),
                    artist: show.author.clone(),
                    album: show.title.clone(),
                    cover: artwork(item).or_else(|| show.cover.clone()),
                    duration: text(item, "duration")
                        .and_then(duration)
                        .unwrap_or_default(),
                    ..Default::default()
                },
                url: Some(url),
            })
        })
        .collect();
    Ok((show, episodes))
}

pub fn read_feed(input: &str) -> Result<(Podcast, Vec<Episode>)> {
    let url = web_url(input).ok_or(INVALID)?;
    let http = reqwest::blocking::Client::builder()
        .user_agent(format!("Rustio/{}", crate::release::VERSION))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|_| INVALID)?;
    let response = checked_response(
        http.get(&url)
            .header("Accept", "application/rss+xml, application/xml, text/xml"),
    )?;
    let data = read_limited(response, 10 * 1024 * 1024)?;
    parse_feed(&url, std::str::from_utf8(&data).map_err(|_| INVALID)?)
}

pub fn feed_episodes(id: &str) -> Result<Vec<Episode>> {
    read_feed(id).map(|(_, episodes)| episodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rss_fallbacks_duration_and_safe_enclosures() {
        let xml = r#"<rss xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel>
          <title><![CDATA[Show]]></title><itunes:owner><itunes:name>User</itunes:name></itunes:owner>
          <image><url>https://host/image</url></image>
          <item><guid>1</guid><itunes:duration>1:03:02</itunes:duration><enclosure url="https://host/audio"/></item>
          <item><guid>1</guid><enclosure url="https://host/old"/></item>
          <item><title>No audio</title></item>
          <item><title>Unsafe</title><enclosure url="file:///private"/></item>
          </channel></rss>"#;
        let (show, episodes) = parse_feed("https://host/feed", xml).unwrap();
        assert_eq!(show.author, "User");
        assert_eq!(episodes.len(), 1);
        assert_eq!(episodes[0].track.duration, 3782);
        assert_eq!(
            episodes[0].track.cover.as_deref(),
            Some("https://host/image")
        );
        assert_ne!(
            parse_feed("https://another/feed", xml).unwrap().1[0]
                .track
                .id,
            episodes[0].track.id
        );
        assert!(parse_feed("id", "<html/>").is_err());
    }
}
