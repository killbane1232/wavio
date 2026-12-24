use roxmltree::{Document, Node};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub at: Option<f64>,
    pub text: String,
    pub pronunciation: String,
    pub translation: String,
    pub cues: Vec<Cue>,
    pub pronunciation_cues: Vec<Cue>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: Option<f64>,
    pub first: usize,
    pub last: usize,
}

/// Illuminated Unicode scalar values, including the fractional part of
/// the current glyph for a smooth sweep through a timed cue.
pub fn progress(cues: &[Cue], position: f64, next: f64) -> f32 {
    let mut complete = 0.;
    for (i, cue) in cues.iter().enumerate() {
        if position < cue.start {
            break;
        }
        let end = cue
            .end
            .or_else(|| cues.get(i + 1).map(|c| c.start))
            .unwrap_or(next)
            .max(cue.start + 0.001);
        let fraction = ((position - cue.start) / (end - cue.start)).clamp(0., 1.) as f32;
        complete = cue.first as f32 + cue.last.saturating_sub(cue.first) as f32 * fraction;
    }
    complete
}

pub fn current(lines: &[Line], seconds: f64) -> Option<usize> {
    let end = lines.partition_point(|line| line.at.unwrap_or_default() <= seconds);
    let at = lines.get(end.checked_sub(1)?)?.at?;
    Some(lines[..end].partition_point(|line| line.at.is_none_or(|t| t < at)))
}

pub fn parse(input: &str) -> Vec<Line> {
    let input = input.trim_start_matches('\u{feff}').trim();
    if input.is_empty() {
        return Vec::new();
    }
    let mut lines = if input.starts_with('<')
        && let Ok(doc) = Document::parse(input)
        && doc.root_element().tag_name().name() == "tt"
    {
        ttml(&doc)
    } else {
        lrc(input)
    };
    lines.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn stamp(value: &str) -> Option<u32> {
    let (minutes, rest) = value.split_once(':')?;
    let (seconds, fraction) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    if !(1..=3).contains(&minutes.len())
        || seconds.len() != 2
        || fraction.len() > 3
        || ![minutes, seconds, fraction]
            .iter()
            .all(|field| field.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let millis = fraction.parse::<u32>().unwrap_or_default() * 10u32.pow(3 - fraction.len() as u32);
    Some(minutes.parse::<u32>().ok()? * 60_000 + seconds.parse::<u32>().ok()? * 1000 + millis)
}

fn lrc(input: &str) -> Vec<Line> {
    let offset = input
        .lines()
        .find_map(|raw| {
            let tag = raw.trim().strip_prefix('[')?.split_once(']')?.0;
            let (key, value) = tag.split_once(':')?;
            key.eq_ignore_ascii_case("offset")
                .then(|| value.trim().parse::<i32>().ok())?
        })
        .unwrap_or(0);
    let mut lines = Vec::new();
    let mut budget = 4 * 1024 * 1024usize;
    for raw in input.lines() {
        let mut starts = Vec::new();
        let mut tags = Vec::new();
        let mut text = String::new();
        let mut cursor = 0;
        for (i, c) in raw.match_indices(['[', '<']) {
            let close = if c == "[" { b']' } else { b'>' };
            let tail = &raw.as_bytes()[i + 1..];
            let Some(len) = tail.iter().take(11).position(|&b| b == close) else {
                continue;
            };
            let Some(time) = stamp(&raw[i + 1..i + 1 + len]) else {
                continue;
            };
            text.push_str(&raw[cursor..i]);
            if c == "[" {
                starts.push(time);
            } else {
                tags.push((time, text.len()));
            }
            cursor = i + len + 2;
        }
        if starts.is_empty() {
            continue;
        }
        text.push_str(&raw[cursor..]);
        let mut cues = Vec::new();
        let mut clean = String::new();
        if !tags.is_empty() {
            clean.push_str(text[..tags[0].1].trim());
            let mut chars = clean.chars().count();
            for (i, &(time, byte)) in tags.iter().enumerate() {
                let to = tags.get(i + 1).map_or(text.len(), |x| x.1);
                let chunk = &text[byte..to];
                let word = collapse(chunk);
                if word.is_empty() {
                    continue;
                }
                if !clean.is_empty()
                    && (chunk.starts_with(char::is_whitespace)
                        || text[..byte].ends_with(char::is_whitespace))
                {
                    chars += 1;
                    clean.push(' ');
                }
                let first = chars;
                chars += word.chars().count();
                clean.push_str(&word);
                let stamp = |t: u32| (i64::from(t) - i64::from(offset)).max(0) as f64 / 1000.;
                cues.push(Cue {
                    start: stamp(time),
                    end: tags.get(i + 1).map(|x| stamp(x.0)),
                    first,
                    last: chars,
                });
            }
        }
        let text = if tags.is_empty() {
            collapse(&text)
        } else {
            clean
        };
        for time in starts {
            let Some(left) =
                budget.checked_sub(text.len() + size_of::<Line>() + cues.len() * size_of::<Cue>())
            else {
                break;
            };
            budget = left;
            let seconds = (i64::from(time) - i64::from(offset)).max(0) as f64 / 1000.0;
            lines.push(Line {
                at: Some(seconds),
                text: text.clone(),
                cues: cues.clone(),
                ..Default::default()
            });
        }
    }
    if lines.is_empty() {
        input
            .lines()
            .map(|line| Line {
                at: None,
                text: line.trim().into(),
                ..Default::default()
            })
            .collect()
    } else if lines.iter().any(|line| !line.text.is_empty()) {
        lines
    } else {
        Vec::new()
    }
}

fn ttml_time(value: &str) -> Option<f64> {
    let value = value.trim();
    let number = |s: &str| {
        if s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            s.parse::<f64>().ok()
        } else {
            None
        }
    };
    let seconds = if let Some((unit, scale)) =
        [("ms", 0.001), ("s", 1.0), ("m", 60.0), ("h", 3600.0)]
            .into_iter()
            .find(|(u, _)| value.ends_with(u))
    {
        number(value.strip_suffix(unit)?)? * scale
    } else {
        let mut seconds = 0.0;
        for (i, field) in value.split(':').enumerate() {
            if i >= 3 {
                return None;
            }
            seconds = seconds * 60.0 + number(field)?;
        }
        seconds
    };
    let millis = (seconds * 1000.0).round();
    millis.is_finite().then_some(millis / 1000.0)
}

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value())
}

/// Normalize text and count glyph positions independently per vocal layer.
/// A word aligned in the original can occupy a different number of characters
/// in the pronunciation, including for two spans sharing the same start time.
#[derive(Default)]
struct TimedText {
    text: String,
    cues: Vec<Cue>,
    chars: usize,
    space: bool,
}

impl TimedText {
    fn push(&mut self, raw: &str, at: Option<f64>, end: Option<f64>) {
        let word = collapse(raw);
        if word.is_empty() {
            self.space = true;
            return;
        }
        if self.chars > 0 && (self.space || raw.starts_with(char::is_whitespace)) {
            self.text.push(' ');
            self.chars += 1;
        }
        self.space = raw.ends_with(char::is_whitespace);
        let first = self.chars;
        self.chars += word.chars().count();
        self.text.push_str(&word);
        if let Some(start) = at {
            self.cues.push(Cue {
                start,
                end,
                first,
                last: self.chars,
            });
        }
    }
}

#[derive(Default)]
struct Voice {
    original: TimedText,
    roman: TimedText,
    translation: String,
}

impl Voice {
    fn line(self, at: Option<f64>) -> Line {
        Line {
            at,
            text: self.original.text,
            cues: self.original.cues,
            pronunciation: self.roman.text,
            pronunciation_cues: self.roman.cues,
            translation: collapse(&self.translation),
        }
    }
}

fn ttml(doc: &Document<'_>) -> Vec<Line> {
    let mut layers = std::collections::HashMap::new();
    for node in doc.descendants().filter(|n| n.tag_name().name() == "text") {
        if let Some(key) = attr(node, "for")
            && let Some(kind) = node
                .ancestors()
                .map(|n| n.tag_name().name())
                .find(|t| matches!(*t, "translation" | "transliteration"))
        {
            layers.entry((key, kind)).or_insert_with(|| {
                let mut text = TimedText::default();
                for child in node.descendants().filter(|n| n.is_text()) {
                    let ancestors = || child.ancestors().take_while(|&n| n != node);
                    let at = ancestors().find_map(|n| attr(n, "begin").and_then(ttml_time));
                    let end = ancestors().find_map(|n| attr(n, "end").and_then(ttml_time));
                    text.push(child.text().unwrap_or_default(), at, end);
                }
                text
            });
        }
    }
    let mut lines = Vec::new();
    for p in doc.descendants().filter(|n| {
        n.tag_name().name() == "p" && n.ancestors().any(|a| a.tag_name().name() == "body")
    }) {
        let mut main = Voice::default();
        let mut background = Voice::default();
        for node in p.descendants() {
            if !node.is_text() && node.tag_name().name() != "br" {
                continue;
            }
            let mut bg = false;
            let mut layer = None;
            let mut end = None;
            let mut at = None;
            for ancestor in node.ancestors().take_while(|&n| n != p) {
                match attr(ancestor, "role") {
                    Some(role @ ("x-translation" | "x-roman")) => layer = Some(role),
                    Some("x-bg") => bg = true,
                    _ => {}
                }
                end = end.or_else(|| attr(ancestor, "end").and_then(ttml_time));
                at = at.or_else(|| attr(ancestor, "begin").and_then(ttml_time));
            }
            let voice = if bg { &mut background } else { &mut main };
            let raw = node.text().unwrap_or(" ");
            match layer {
                Some("x-translation") => voice.translation.push_str(raw),
                Some("x-roman") => voice.roman.push(raw, at, end),
                _ => voice.original.push(raw, at, end),
            }
        }
        if let Some(key) = attr(p, "key") {
            if main.translation.is_empty()
                && let Some(layer) = layers.remove(&(key, "translation"))
            {
                main.translation = layer.text;
            }
            if main.roman.text.is_empty()
                && let Some(layer) = layers.remove(&(key, "transliteration"))
            {
                main.roman = layer;
            }
        }
        let start = attr(p, "begin")
            .and_then(ttml_time)
            .or_else(|| main.original.cues.first().map(|c| c.start));
        let bg_start = background.original.cues.first().map(|c| c.start).or(start);
        if !main.original.text.is_empty() {
            lines.push(main.line(start));
        }
        if !background.original.text.is_empty() {
            lines.push(background.line(bg_start));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lrc_retains_repetitions_and_first_translation() {
        let lines = parse("[offset: +250]\n[ar:test]\n[01:10.123][00:03.5]A\nB[0:03:50]\n[00:04]C");
        assert_eq!(lines.len(), 4);
        assert_eq!(
            lines[0],
            Line {
                at: Some(3.25),
                text: "A".into(),
                ..Default::default()
            }
        );
        assert_eq!(lines[1].at, Some(3.25));
        assert_eq!(lines[3].at, Some(69.873));
        assert_eq!(current(&lines, 3.0), None);
        assert_eq!(current(&lines, 3.5), Some(0));
        assert_eq!(current(&lines, 3.75), Some(2));
    }

    #[test]
    fn enhanced_lrc_keeps_unicode_and_removes_word_timing() {
        let lines = parse("\u{feff}[offset:-500]\r\n[00:09.2]Пример <00:09.8>文字<00:10>");
        assert_eq!(lines[0].at, Some(9.7));
        assert_eq!(lines[0].text, "Пример 文字");
        assert_eq!(progress(&lines[0].cues, 10.4, 11.).round(), 8.);
        assert!(parse("[00:00.00]").is_empty());
    }

    #[test]
    fn untimed_text_keeps_stanza_breaks() {
        let lines = parse("[A]\n\nБ");
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].text, "");
        assert_eq!(current(&lines, 10.0), None);
    }

    #[test]
    fn namespaced_ttml_handles_spans_and_background_separately() {
        let lines = parse(
            r#"<tt xmlns="urn:ttml" xmlns:m="urn:metadata"><body><div>
            <p begin="00:00:04.25">D</p>
            <p><span begin="1000ms">A</span> <span begin="01.50s">B</span>
            <span m:role="x-translation">X</span><span m:role="x-bg" begin="0.05m">C</span></p>
        </div></body></tt>"#,
        );
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].translation, "X");
        assert_eq!(progress(&lines[0].cues, 1.25, 3.), 0.5);
        assert_eq!(lines[0].at, Some(1.0));
        assert_eq!(lines[0].text, "A B");
        assert_eq!(lines[1].at, Some(3.0));
        assert_eq!(lines[1].text, "C");
        assert_eq!(lines[2].at, Some(4.25));
        assert_eq!(ttml_time("NaN"), None);
        assert_eq!(ttml_time("01:02:03.4"), Some(3723.4));
    }
    #[test]
    fn pronunciation_timing_has_independent_positions_and_metadata_fallback() {
        let input = r#"<tt><head><transliteration><text for="B"><span begin="5s">Z</span></text></transliteration></head>
        <body><p begin="1s"><span begin="1s" end="2s">一</span><span role="x-roman"><span begin="1s" end="2s">AA</span> <span begin="2s" end="3s">BBB</span></span></p><p key="B" begin="5s">二</p></body></tt>"#;
        let lines = parse(input);
        assert_eq!(lines[0].pronunciation, "AA BBB");
        assert_eq!(progress(&lines[0].cues, 1.5, 5.), 0.5);
        assert_eq!(progress(&lines[0].pronunciation_cues, 1.5, 5.), 1.);
        assert_eq!(progress(&lines[0].pronunciation_cues, 2.5, 5.), 4.5);
        assert_eq!(lines[1].pronunciation, "Z");
        assert_eq!(lines[1].pronunciation_cues[0].start, 5.);
    }
}
