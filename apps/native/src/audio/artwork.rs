use egui::ColorImage;
use image::{RgbImage, codecs::jpeg::JpegEncoder, imageops};
use sha2::{Digest, Sha256};
use std::io;
use std::path::Path;

pub fn name(scope: &str, id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update((scope.len() as u64).to_le_bytes());
    hash.update(scope);
    hash.update(id);
    format!("{:x}.jpg", hash.finalize())
}

pub fn save(dir: &Path, name: &str, image: &ColorImage) -> io::Result<()> {
    let [width, height] = image.size.map(|x| x as u32);
    let pixels = RgbImage::from_fn(width, height, |x, y| {
        let c = image[(x as usize, y as usize)];
        image::Rgb([c.r(), c.g(), c.b()])
    });
    let thumb = imageops::thumbnail(&pixels, width.min(256), height.min(256));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    JpegEncoder::new_with_quality(&mut temp, 82)
        .encode_image(&thumb)
        .map_err(io::Error::other)?;
    temp.persist(dir.join(name))?;
    Ok(())
}

pub fn prune(dir: &Path) {
    let Ok(files) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries = files
        .flatten()
        .filter_map(|file| {
            if file.path().extension()? != "jpg" {
                return None;
            }
            Some((file.metadata().ok()?.modified().ok()?, file.path()))
        })
        .collect::<Vec<_>>();
    entries.sort_unstable_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, path) in entries.into_iter().skip(96) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_is_small_and_names_do_not_leak_server_identifiers() {
        let dir = tempfile::tempdir().unwrap();
        let key = name("one", "album/secret");
        assert_ne!(key, name("two", "album/secret"));
        assert!(!key.contains("secret"));
        let image = ColorImage::filled([512, 512], egui::Color32::RED);
        save(dir.path(), &key, &image).unwrap();
        assert_eq!(
            image::image_dimensions(dir.path().join(key)).unwrap(),
            (256, 256)
        );
        for i in 0..100 {
            std::fs::write(dir.path().join(format!("{i}.jpg")), []).unwrap();
        }
        prune(dir.path());
        assert_eq!(dir.path().read_dir().unwrap().count(), 96);
    }
}
