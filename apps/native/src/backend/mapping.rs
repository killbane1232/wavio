use super::{Album, Artist, Library, Playlist, Result, Station, Track};
use serde_json::Value;

pub(super) fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub(super) fn jelly_list(response: &Value) -> Result<&[Value]> {
    response["Items"]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| "Invalid Jellyfin response".into())
}

pub(super) fn items<T>(value: &Value, parse: fn(&Value) -> Option<T>) -> Vec<T> {
    list(value).iter().filter_map(parse).collect()
}

pub(super) fn lines(
    value: &Value,
    key: &str,
    time: &str,
    units_per_ms: i64,
    offset: i64,
) -> String {
    list(value)
        .iter()
        .filter_map(|line| {
            let text = line[key].as_str()?;
            let Some(start) = line[time].as_i64() else {
                return Some(text.to_owned());
            };
            let ms = (start.saturating_add(units_per_ms / 2) / units_per_ms)
                .saturating_sub(offset)
                .max(0);
            Some(format!(
                "[{:02}:{:02}.{:03}]{text}",
                ms / 60_000,
                ms / 1000 % 60,
                ms % 1000
            ))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

fn first(values: &[&Value]) -> String {
    values
        .iter()
        .map(|v| text(v))
        .find(|v| !v.is_empty())
        .unwrap_or_default()
}

fn nonempty(value: &Value) -> Option<String> {
    let v = text(value);
    (!v.is_empty()).then_some(v)
}

pub(super) fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_else(|| {
        value
            .as_f64()
            .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
            .unwrap_or_default()
            .round() as u64
    })
}

fn u32_field(value: &Value) -> u32 {
    number(value).try_into().unwrap_or_default()
}

fn starred(value: &Value) -> bool {
    value.as_bool().unwrap_or_else(|| nonempty(value).is_some())
}

pub(super) fn track(v: &Value) -> Option<Track> {
    Some(Track {
        podcast: false,
        audiobook: v["type"] == "audiobook",
        id: nonempty(&v["id"])?,
        title: first(&[&v["title"], &v["name"]]),
        artist: first(&[&v["artist"], &v["artists"][0]["name"]]),
        artist_id: first(&[&v["artistId"], &v["artists"][0]["id"]]),
        album: text(&v["album"]),
        album_id: text(&v["albumId"]),
        duration: number(&v["duration"]),
        cover: nonempty(&v["coverArt"]),
        starred: starred(&v["starred"]),
        rating: number(&v["userRating"]).min(5) as u8,
        track: u32_field(&v["track"]),
        year: u32_field(&v["year"]),
        genre: first(&[&v["genre"], &v["genres"][0]["name"]]),
        suffix: text(&v["suffix"]),
        codec: String::new(),
        bitrate: u32_field(&v["bitRate"]),
        sample_rate: u32_field(&v["samplingRate"]),
        replay_gain: crate::sound::ReplayGain::server(&v["replayGain"]),
    })
}

pub(super) fn album(v: &Value) -> Option<Album> {
    Some(Album {
        id: nonempty(&v["id"])?,
        title: first(&[&v["name"], &v["title"]]),
        artist: first(&[&v["artist"], &v["artists"][0]["name"]]),
        artist_id: first(&[&v["artistId"], &v["artists"][0]["id"]]),
        count: number(&v["songCount"]) as usize,
        year: u32_field(&v["year"]),
        duration: number(&v["duration"]),
        cover: nonempty(&v["coverArt"]),
        starred: starred(&v["starred"]),
    })
}

pub(super) fn artist(v: &Value) -> Option<Artist> {
    Some(Artist {
        id: nonempty(&v["id"])?,
        name: text(&v["name"]),
        count: number(&v["albumCount"]) as usize,
        cover: nonempty(&v["coverArt"]),
        starred: starred(&v["starred"]),
    })
}

pub(super) fn playlist(v: &Value) -> Option<Playlist> {
    Some(Playlist {
        smart: !v["validUntil"].is_null(),
        id: nonempty(&v["id"])?,
        name: text(&v["name"]),
        owner: text(&v["owner"]),
        count: number(&v["songCount"]) as usize,
        duration: number(&v["duration"]),
        cover: nonempty(&v["coverArt"]),
    })
}

pub(super) fn station(v: &Value) -> Option<Station> {
    Some(Station {
        id: nonempty(&v["id"])?,
        name: text(&v["name"]),
        url: media_url(&v["streamUrl"])?,
        image: None,
        homepage: first(&[&v["homePageUrl"], &v["homepageUrl"]]),
    })
}

pub(super) fn media_url(value: &Value) -> Option<String> {
    web_url(value.as_str()?)
}

pub(super) fn web_url(input: &str) -> Option<String> {
    let url = url::Url::parse(input).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.into())
}

pub(super) fn library(v: &Value) -> Library {
    Library {
        tracks: items(&v["song"], track),
        albums: items(&v["album"], album),
        artists: items(&v["artist"], artist),
    }
}

fn performer(v: &Value) -> String {
    nonempty(&v["AlbumArtist"]).unwrap_or_else(|| {
        list(&v["Artists"])
            .iter()
            .filter_map(|name| name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    })
}

fn performer_id(v: &Value) -> String {
    first(&[&v["AlbumArtists"][0]["Id"], &v["ArtistItems"][0]["Id"]])
}

fn duration(v: &Value) -> u64 {
    number(&v["RunTimeTicks"]).saturating_add(5_000_000) / 10_000_000
}

pub(super) fn jelly_track(v: &Value) -> Option<Track> {
    let source = &v["MediaSources"][0];
    let audio = list(&source["MediaStreams"])
        .iter()
        .find(|stream| stream["Type"] == "Audio");
    let bps = source["Bitrate"]
        .as_u64()
        .or_else(|| audio.and_then(|a| a["BitRate"].as_u64()));
    Some(Track {
        podcast: false,
        audiobook: v["Type"] == "AudioBook",
        id: nonempty(&v["Id"])?,
        title: text(&v["Name"]),
        artist: performer(v),
        album: text(&v["Album"]),
        artist_id: performer_id(v),
        album_id: text(&v["AlbumId"]),
        duration: duration(v),
        cover: nonempty(&v["AlbumId"]).or_else(|| nonempty(&v["Id"])),
        starred: v["UserData"]["IsFavorite"] == true,
        rating: number(&v["UserData"]["Rating"]).min(5) as u8,
        track: u32_field(&v["IndexNumber"]),
        year: u32_field(&v["ProductionYear"]),
        genre: first(&[&v["Genres"][0], &v["GenreItems"][0]["Name"]]),
        sample_rate: audio
            .map(|stream| u32_field(&stream["SampleRate"]))
            .unwrap_or_default(),
        codec: audio
            .map(|stream| text(&stream["Codec"]).to_ascii_lowercase())
            .unwrap_or_default(),
        suffix: first(&[&source["Container"], &v["Container"]])
            .split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned(),
        replay_gain: Default::default(),
        bitrate: (bps.unwrap_or_default().saturating_add(500) / 1000)
            .try_into()
            .unwrap_or_default(),
    })
}

pub(super) fn jelly_album(v: &Value) -> Option<Album> {
    Some(Album {
        id: nonempty(&v["Id"])?,
        title: text(&v["Name"]),
        artist: performer(v),
        artist_id: performer_id(v),
        count: number(
            v.get("ChildCount")
                .filter(|c| !c.is_null())
                .unwrap_or(&v["SongCount"]),
        ) as usize,
        year: u32_field(&v["ProductionYear"]),
        duration: duration(v),
        cover: nonempty(&v["Id"]),
        starred: v["UserData"]["IsFavorite"] == true,
    })
}

pub(super) fn jelly_artist(v: &Value) -> Option<Artist> {
    Some(Artist {
        id: nonempty(&v["Id"])?,
        name: text(&v["Name"]),
        count: number(
            v.get("AlbumCount")
                .filter(|c| !c.is_null())
                .unwrap_or(&v["ChildCount"]),
        ) as usize,
        cover: nonempty(&v["Id"]),
        starred: v["UserData"]["IsFavorite"] == true,
    })
}

pub(super) fn jelly_playlist(v: &Value) -> Option<Playlist> {
    Some(Playlist {
        smart: false,
        id: nonempty(&v["Id"])?,
        name: text(&v["Name"]),
        owner: String::new(),
        count: number(&v["ChildCount"]) as usize,
        duration: duration(v),
        cover: nonempty(&v["Id"]),
    })
}

// Both servers expose either simple line timings (kept as LRC) or extra
// information LRC cannot express. Normalize the latter to the player's TTML
// subset. Timings below are absolute milliseconds, with offsets applied once.
struct LyricLine<'a> {
    text: &'a str,
    start: Option<i64>,
    end: Option<i64>,
    cues: Vec<Cue<'a>>,
}

struct Cue<'a> {
    text: &'a str,
    start: i64,
    end: Option<i64>,
}

fn xml_text(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\r' | '\n' => out.push(ch),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => (),
            _ => out.push(ch),
        }
    }
}

fn time_attr(out: &mut String, name: &str, ms: i64) {
    use std::fmt::Write as _;
    let _ = write!(out, " {name}=\"{}.{:03}s\"", ms / 1000, ms % 1000);
}

impl LyricLine<'_> {
    fn render(&self, out: &mut String) {
        let mut tail = self.text;
        for (i, cue) in self.cues.iter().enumerate() {
            // Servers disagree on byteStart/byteEnd (UTF-8 vs UTF-16 and
            // inclusive vs exclusive). Keep the original text's whitespace,
            // punctuation and unmarked runs, even around repeated syllables.
            let token = cue.text.trim();
            if token.is_empty() {
                continue;
            }
            let Some((before, after)) = tail.split_once(token) else {
                break;
            };
            xml_text(out, before);
            out.push_str("<span");
            time_attr(out, "begin", cue.start);
            let end = cue
                .end
                .or_else(|| self.cues.get(i + 1).map(|c| c.start))
                .or(self.end)
                .unwrap_or_else(|| cue.start.saturating_add(600));
            time_attr(out, "end", end.max(cue.start));
            out.push('>');
            xml_text(out, token);
            out.push_str("</span>");
            tail = after;
        }
        xml_text(out, tail);
    }
}

fn ttml(main: &[LyricLine<'_>], layers: &[(&str, Vec<LyricLine<'_>>)]) -> String {
    // Translation / pronunciation lines may skip verses or span several
    // lines of their own. Bucket them by timestamp, or index for plain text.
    let mut starts: Vec<_> = main
        .iter()
        .enumerate()
        .filter_map(|(i, l)| l.start.map(|ms| (ms, i)))
        .collect();
    starts.sort_unstable();
    starts.dedup_by_key(|(ms, _)| *ms);
    let mut extras = vec![Vec::new(); main.len()];
    for (role, lines) in layers {
        for (i, line) in lines.iter().enumerate() {
            let index = if let Some(at) = line.start
                && !starts.is_empty()
            {
                let slot = starts
                    .partition_point(|(ms, _)| *ms <= at)
                    .saturating_sub(1);
                starts[slot].1
            } else {
                i
            };
            if let Some(bucket) = extras.get_mut(index)
                && !line.text.trim().is_empty()
            {
                bucket.push((role, line));
            }
        }
    }
    let mut result = String::from("<tt><body>");
    for (line, extra) in main.iter().zip(extras) {
        result.push_str("<p");
        if let Some(start) = line.start {
            time_attr(&mut result, "begin", start);
        }
        result.push('>');
        line.render(&mut result);
        let mut previous_layer = None;
        for (role, other) in extra {
            result.push_str("<span role=\"");
            result.push_str(role);
            result.push_str("\">");
            if previous_layer == Some(role) {
                result.push(' ');
            }
            previous_layer = Some(role);
            other.render(&mut result);
            result.push_str("</span>");
        }
        result.push_str("</p>");
    }
    result.push_str("</body></tt>");
    result
}

fn subsonic_layer(layer: &Value, default_offset: i64) -> Vec<LyricLine<'_>> {
    let offset = layer["offset"].as_i64().unwrap_or(default_offset);
    let stamp = |v: &Value| v.as_i64().map(|n| n.saturating_sub(offset).max(0));
    let mut rows: Vec<_> = list(&layer["line"])
        .iter()
        .map(|row| LyricLine {
            text: row["value"].as_str().unwrap_or_default(),
            start: stamp(&row["start"]),
            end: None,
            cues: vec![],
        })
        .collect();
    for cue_line in list(&layer["cueLine"]) {
        let Some(row) = cue_line["index"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| rows.get_mut(i))
        else {
            continue;
        };
        row.cues = list(&cue_line["cue"])
            .iter()
            .filter_map(|cue| {
                Some(Cue {
                    text: cue["value"].as_str()?,
                    start: stamp(&cue["start"])?,
                    end: stamp(&cue["end"]),
                })
            })
            .collect();
        row.start = row
            .start
            .or_else(|| stamp(&cue_line["start"]))
            .or_else(|| row.cues.first().map(|c| c.start));
        row.end = stamp(&cue_line["end"]);
    }
    rows
}

pub(super) fn structured_lyrics(value: &Value) -> String {
    let layers = list(value);
    let populated = |layer: &&Value| {
        list(&layer["line"])
            .iter()
            .any(|row| row["value"].as_str().is_some_and(|s| !s.trim().is_empty()))
    };
    // Prefer a synced karaoke main layer. A blank tagged sidecar must not
    // suppress a later usable layer or the app's optional fallback provider.
    let Some(main) = layers
        .iter()
        .filter(populated)
        .filter(|v| matches!(v["kind"].as_str(), None | Some("" | "main")))
        .min_by_key(|v| {
            let synced = v["synced"] == true
                || list(&v["line"])
                    .iter()
                    .any(|line| line["start"].is_number());
            let words = list(&v["cueLine"])
                .iter()
                .any(|row| !list(&row["cue"]).is_empty());
            (!synced, !words)
        })
    else {
        return String::new();
    };
    let offset = main["offset"].as_i64().unwrap_or_default();
    let extra: Vec<_> = [
        ("translation", "x-translation"),
        ("pronunciation", "x-roman"),
    ]
    .into_iter()
    .filter_map(|(kind, role)| {
        let layer = layers
            .iter()
            .filter(populated)
            .find(|v| v["kind"] == kind)?;
        Some((role, subsonic_layer(layer, offset)))
    })
    .collect();
    if extra.is_empty() && list(&main["cueLine"]).is_empty() {
        return lines(&main["line"], "value", "start", 1, offset);
    }
    ttml(&subsonic_layer(main, offset), &extra)
}

pub(super) fn jelly_lyrics(value: &Value) -> String {
    let rows = list(value);
    if !rows
        .iter()
        .any(|row| row["Text"].as_str().is_some_and(|s| !s.trim().is_empty()))
    {
        return String::new();
    }
    if rows.iter().all(|row| list(&row["Cues"]).is_empty()) {
        return lines(value, "Text", "Start", 10_000, 0);
    }
    let ms = |v: &Value| v.as_i64().map(|n| n.saturating_add(5000).max(0) / 10_000);
    let main: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let text = row["Text"].as_str().unwrap_or_default();
            // Jellyfin positions are UTF-16 code units. Reject offsets that land
            // inside a surrogate pair instead of slicing an invalid UTF-8 string.
            let mut boundaries = vec![Some(0)];
            for (at, ch) in text.char_indices() {
                if ch.len_utf16() == 2 {
                    boundaries.push(None);
                }
                boundaries.push(Some(at + ch.len_utf8()));
            }
            let offset = |v: &Value| {
                boundaries
                    .get(usize::try_from(v.as_u64()?).ok()?)
                    .copied()
                    .flatten()
            };
            let cues: Vec<_> = list(&row["Cues"])
                .iter()
                .filter_map(|cue| {
                    Some(Cue {
                        text: text.get(offset(&cue["Position"])?..offset(&cue["EndPosition"])?)?,
                        start: ms(&cue["Start"])?,
                        end: ms(&cue["End"]),
                    })
                })
                .collect();
            LyricLine {
                text,
                start: ms(&row["Start"]).or_else(|| cues.first().map(|c| c.start)),
                end: rows.get(i + 1).and_then(|next| ms(&next["Start"])),
                cues,
            }
        })
        .collect();
    ttml(&main, &[])
}

#[cfg(test)]
mod lyric_tests {
    use super::*;
    use roxmltree::Document;
    use serde_json::json;

    #[test]
    fn offsets_and_layer_alignment_survive_escaped_word_cues() {
        let xml = structured_lyrics(&json!([
            {"kind":"main","synced":true,"line":[{"value":"  ","start":0}]},
            {"kind":"translation","line":[{"value":"A & B","start":1350},{"value":"C","start":3300}]},
            {"kind":"main","line":[{"value":"plain version"}]},
            {"kind":"main","offset":150,"line":[{"value":"A < B","start":1150},{"value":"字","start":3150}],
              "cueLine":[{"index":0,"cue":[{"value":"A","start":1150},{"value":"B","start":1550,"end":2000}]}]},
            {"kind":"pronunciation","line":[{"value":"a"},{"value":"b"}]}
        ]));
        let doc = Document::parse(&xml).unwrap();
        let lines: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("p")).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].attribute("begin"), Some("1.000s"));
        assert_eq!(lines[1].attribute("begin"), Some("3.000s"));
        let spans: Vec<_> = lines[0].children().filter(|n| n.is_element()).collect();
        assert_eq!(spans[0].attribute("end"), Some("1.400s"));
        assert_eq!(spans[1].attribute("end"), Some("1.850s"));
        assert_eq!(spans[2].attribute("role"), Some("x-translation"));
        assert_eq!(spans[2].text(), Some("A & B"));
        assert_eq!(spans[3].attribute("role"), Some("x-roman"));
        assert!(xml.contains(" &lt; "));
        let rendered = crate::lyrics::parse(&xml);
        assert_eq!(rendered[0].text, "A < B");
        assert_eq!(rendered[0].translation, "A & B");
        assert_eq!(rendered[0].pronunciation, "a");
        assert_eq!(rendered[0].cues.len(), 2);
        assert!(xml.contains("role=\"x-roman\">b</span>"));
    }

    #[test]
    fn jellyfin_cues_use_ticks_and_utf16_and_keep_unmarked_text() {
        let xml = jelly_lyrics(&json!([{"Text":"🌐 (A)","Start":10_000_000,"Cues":[
            {"Position":1,"EndPosition":2,"Start":1},
            {"Position":0,"EndPosition":2,"Start":10_000_000,"End":12_000_000},
            {"Position":4,"EndPosition":5,"Start":20_000_000}
        ]}]));
        let doc = Document::parse(&xml).unwrap();
        let spans: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("span"))
            .collect();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text(), Some("🌐"));
        assert_eq!(spans[0].attribute("end"), Some("1.200s"));
        assert_eq!(spans[1].text(), Some("A"));
        assert_eq!(spans[1].attribute("begin"), Some("2.000s"));
        assert!(xml.ends_with("A</span>)</p></body></tt>"));
    }

    #[test]
    fn empty_layers_and_malformed_cues_do_not_discard_usable_text() {
        assert!(structured_lyrics(&json!([{"line":[{"start":1200,"value":""}]}])).is_empty());
        assert_eq!(
            structured_lyrics(&json!([{"line":[{"start":1300,"value":"x"}]}])),
            "[00:01.300]x"
        );
        let text = structured_lyrics(
            &json!([{"line":[{"value":"<plain>"}],"cueLine":[{"index":77,"cue":[]}]}]),
        );
        assert!(text.contains("&lt;plain&gt;"));
    }
}
