use egui::{
    ColorImage, Context, FontData, FontDefinitions, FontFamily, TextureHandle, TextureOptions,
};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const LANGUAGES: [(&str, &str); 9] = [
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("it", "Italiano"),
    ("pl", "Polski"),
    ("pt-BR", "Português"),
    ("ru", "Русский"),
    ("zh-CN", "中文"),
];

macro_rules! locales {
    ($($lang:literal),*) => {
        [$(include_str!(concat!("../../mobile/i18n/", $lang, ".json"))),*]
    }
}

pub fn language(tag: &str) -> &'static str {
    let short = tag.split(['_', '-', '.']).next().unwrap_or_default();
    LANGUAGES
        .iter()
        .find(|(code, _)| code.starts_with(short) && short.len() == 2)
        .map_or("en", |x| x.0)
}

fn load(code: &str) -> Value {
    const FILES: [&str; 9] = locales!("en", "de", "es", "fr", "it", "pl", "pt-BR", "ru", "zh-CN");
    let index = LANGUAGES
        .iter()
        .position(|(tag, _)| *tag == code)
        .unwrap_or_default();
    let mut data: Value =
        serde_json::from_str(FILES[index]).expect("Invalid Rustio translation file");
    let mut translations = data["translation"].take();
    brand_text(&mut translations);
    translations
}

// Keep the shared source catalogs, identifiers and links intact. This runs
// only when loading a language, never while rendering individual strings.
fn brand_text(value: &mut Value) {
    match value {
        Value::Object(map) => map.values_mut().for_each(brand_text),
        Value::Array(items) => items.iter_mut().for_each(brand_text),
        Value::String(text) if text.contains("Wavio") || text.contains("wavio") => {
            *text = text
                .split_inclusive(char::is_whitespace)
                .map(|part| {
                    if part.contains("://") || part.contains('@') {
                        part.to_owned()
                    } else {
                        part.replace("Wavio", "Rustio").replace("wavio", "rustio")
                    }
                })
                .collect();
        }
        _ => {}
    }
}

static ENGLISH: LazyLock<Value> = LazyLock::new(|| load("en"));

pub struct Strings(Value);

impl Strings {
    pub fn new(code: &str) -> Self {
        Self(if code == "en" {
            Value::Null
        } else {
            load(code)
        })
    }

    pub fn subsonic_error(&self, code: u32) -> Option<&str> {
        let key = code.to_string();
        [&self.0, &ENGLISH].into_iter().find_map(|root| {
            root["openSubsonic"]["errorCodes"][&key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
        })
    }

    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        for root in [&self.0, &ENGLISH] {
            let mut item = if key.starts_with("auth.") {
                root
            } else {
                &root["app"]
            };
            for part in key.split('.') {
                item = &item[part];
            }
            if let Some(text) = item.as_str().filter(|s| !s.trim().is_empty()) {
                return text;
            }
        }
        debug_assert!(false, "Missing translation {key}");
        key
    }
}

pub fn install_fonts(ctx: &Context) {
    let mut defs = FontDefinitions::default();
    let regular = FontFamily::Proportional;
    let bold = FontFamily::Name("Inter Bold".into());
    let mut fallback = defs.families[&regular].clone();
    for path in [
        "/system/fonts/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            let mut data = FontData::from_owned(bytes);
            if path.contains("NotoSansCJK") {
                data.index = 2;
            }
            defs.font_data.insert("CJK".into(), data.into());
            fallback.push("CJK".into());
            break;
        }
    }
    for (family, name, bytes) in [
        (
            regular,
            "Inter",
            &include_bytes!("../assets/Inter_400Regular.ttf")[..],
        ),
        (
            bold,
            "Inter Bold",
            &include_bytes!("../assets/Inter_700Bold.ttf")[..],
        ),
    ] {
        defs.font_data
            .insert(name.into(), FontData::from_static(bytes).into());
        let mut fonts = fallback.clone();
        fonts.insert(0, name.into());
        defs.families.insert(family, fonts);
    }
    ctx.set_fonts(defs);
}

static ICONS: LazyLock<HashMap<String, String>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/lucide.json")).unwrap());

fn rasterize(name: &str) -> ColorImage {
    let (name, fill) = name
        .strip_suffix("-filled")
        .map_or((name, "none"), |n| (n, "white"));
    let svg = match name {
        "navidrome" => include_str!("../../mobile/assets/images/navidrome.svg").to_string(),
        "opensubsonic" => include_str!("../../mobile/assets/images/opensubsonic.svg").to_string(),
        "jellyfin" => include_str!("../../mobile/assets/images/jellyfin.svg").to_string(),
        "logo" => include_str!("../../mobile/assets/images/logo.svg").to_string(),
        _ => format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="{fill}" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
            ICONS[name]
        ),
    };
    let tree = resvg::usvg::Tree::from_str(&svg, &Default::default()).expect("Invalid bundled SVG");
    let size = if name == "logo" { 192 } else { 96 };
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).unwrap();
    let scale = size as f32 / tree.size().width();
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    ColorImage::from_rgba_premultiplied([size as usize; 2], pixmap.data())
}

pub fn icon_texture(ctx: &Context, name: &str) -> TextureHandle {
    let id = egui::Id::new(("lucide", name));
    if let Some(tex) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return tex;
    }
    let tex = ctx.load_texture(name, rasterize(name), TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branding_changes_visible_names_but_preserves_links_and_keys() {
        let mut sample = serde_json::json!({"wavio":"Wavio (wavio) https://github.com/user/wavio"});
        brand_text(&mut sample);
        assert_eq!(
            sample["wavio"],
            "Rustio (rustio) https://github.com/user/wavio"
        );
    }

    #[test]
    fn translations_and_assets() {
        for (locale, _) in LANGUAGES {
            assert_eq!(locale, language(locale));
            let strings = Strings::new(locale);
            assert_ne!(strings.t("auth.login.title"), "");
            assert!(!strings.t("update.description").contains("Wavio"));
        }
        assert!(
            Strings::new("en")
                .t("update.description")
                .contains("Rustio")
        );
        assert_eq!(Strings::new("ru").t("shared.tabs.home"), "Главная");
        for name in ICONS.keys().map(String::as_str).chain([
            "navidrome",
            "jellyfin",
            "opensubsonic",
            "logo",
        ]) {
            assert!(rasterize(name).pixels.iter().any(|p| p.a() > 0), "{name}");
        }
    }
}
