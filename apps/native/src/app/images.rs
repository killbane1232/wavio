use super::*;
use egui::{Color32, ColorImage, TextureHandle, TextureOptions};
use image::ImageReader;
use std::io::{Cursor, Read};

pub struct Covers {
    images: LruCache<String, Option<(TextureHandle, Color32)>>,
    loading: HashSet<String>,
}

impl Default for Covers {
    fn default() -> Self {
        Self {
            images: LruCache::new(72.try_into().unwrap()),
            loading: HashSet::new(),
        }
    }
}

pub(super) fn external(url: &str) -> Option<Vec<u8>> {
    let source = url::Url::parse(url).ok()?;
    if source.scheme() != "https" || !source.username().is_empty() || source.password().is_some() {
        return None;
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut bytes = Vec::new();
    client
        .get(source)
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .take(8 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

fn decode(bytes: Vec<u8>) -> Option<(ColorImage, Color32)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    decoder.limits(limits);
    let art = decoder.decode().ok()?;
    let size = art.width().min(art.height()).min(512);
    if size == 0 {
        return None;
    }
    let pix = art
        .resize_to_fill(size, size, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let mut colors = [[0u32; 4]; 512];
    for pixel in pix.pixels().step_by(13) {
        let [r, g, b, _] = pixel.0.map(u32::from);
        let bin = &mut colors[((r >> 5) * 64 + (g >> 5) * 8 + (b >> 5)) as usize];
        bin[0] += r;
        bin[1] += g;
        bin[2] += b;
        bin[3] += 1;
    }
    let [r, g, b, n] = colors.into_iter().max_by_key(|bin| bin[3])?;
    let shade = |x: u32| (x / n).clamp(35, 178) as u8;
    Some((
        ColorImage::from_rgba_unmultiplied([size as usize; 2], pix.as_raw()),
        Color32::from_rgb(shade(r), shade(g), shade(b)),
    ))
}

impl Rustio {
    pub fn cover(&mut self, id: Option<&str>) -> Option<(TextureHandle, Color32)> {
        let id = id?;
        if let Some(value) = self.covers.images.get(id) {
            return value.clone();
        }
        if self.covers.loading.len() >= 12 || self.covers.loading.contains(id) {
            return None;
        }
        let c = self.catalog.clone()?;
        let scope = c.files.scope();
        let offline = self.offline;
        self.covers.loading.insert(id.into());
        let target = id.to_owned();
        let key = target.clone();
        let ctx = self.ctx.clone();
        self.jobs.run(
            Group::Covers,
            move || {
                let bytes = c.files.cover(&target).or_else(|| {
                    if let Some(url) = target.strip_prefix("taddy-cover:") {
                        external(url)
                    } else if offline {
                        None
                    } else {
                        c.client?.cover(&target, 512).ok()
                    }
                })?;
                let (image, color) = decode(bytes)?;
                crate::audio::cache_artwork(&scope, &target, &image);
                Some((
                    ctx.load_texture("art", image, TextureOptions::LINEAR),
                    color,
                ))
            },
            move |app, result| {
                app.covers.loading.remove(&key);
                app.covers.images.put(key, result);
            },
        );
        None
    }
}
