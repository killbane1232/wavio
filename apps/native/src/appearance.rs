use crate::backend::Playlist;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SwipeAction {
    Off,
    #[default]
    AddToQueue,
    PlayNext,
    Favorite,
    Rate,
    ShowInfo,
    AddToPlaylist,
}

impl SwipeAction {
    pub const OPTIONS: [Self; 7] = [
        Self::Off,
        Self::AddToQueue,
        Self::PlayNext,
        Self::Favorite,
        Self::Rate,
        Self::ShowInfo,
        Self::AddToPlaylist,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::AddToQueue => "addToQueue",
            Self::PlayNext => "playNext",
            Self::Favorite => "favorite",
            Self::Rate => "rate",
            Self::ShowInfo => "showInfo",
            Self::AddToPlaylist => "addToPlaylist",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Off => "x",
            Self::AddToQueue => "list-end",
            Self::PlayNext => "list-start",
            Self::Favorite => "heart",
            Self::Rate => "star",
            Self::ShowInfo => "info",
            Self::AddToPlaylist => "list-plus",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LayerKind {
    Original,
    Pronunciation,
    Translation,
}

impl LayerKind {
    pub const ORDER: [Self; 3] = [Self::Original, Self::Pronunciation, Self::Translation];

    pub fn key(self) -> &'static str {
        match self {
            Self::Original => "player.lyricsLayerOriginal",
            Self::Pronunciation => "player.pronunciation",
            Self::Translation => "player.translation",
        }
    }
}

pub struct LyricLayer {
    pub kind: LayerKind,
    pub size: f32,
    pub lead: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub show_empty: bool,
    pub pin_favorites: bool,
    pub shuffle_library: bool,
    pub shortcuts: u8,
    pub swipe: SwipeAction,
    pub podcasts: bool,
    pub radio: bool,
    pub audiobooks: bool,
    pub detect_folders: bool,
    pub separator: String,
    pub haptics: bool,
    pub layer_order: [LayerKind; 3],
    pub layer_sizes: [u8; 3],
    pub layer_visible: [bool; 3],
    pub lead: LayerKind,
}

pub const SEPARATORS: [&str; 4] = [" - ", " / ", " | ", " > "];
pub const TEXT_SIZES: [f32; 5] = [14., 17., 20., 24., 30.];

impl Default for Appearance {
    fn default() -> Self {
        Self {
            show_empty: true,
            pin_favorites: true,
            shuffle_library: true,
            shortcuts: 8,
            swipe: SwipeAction::default(),
            podcasts: true,
            radio: true,
            audiobooks: true,
            detect_folders: false,
            separator: SEPARATORS[0].into(),
            haptics: true,
            layer_order: LayerKind::ORDER,
            layer_visible: [true, false, false],
            layer_sizes: [3, 0, 0],
            lead: LayerKind::Original,
        }
    }
}

impl Appearance {
    pub fn shortcut_count(&self) -> usize {
        usize::from(self.shortcuts.clamp(2, 20)).next_multiple_of(2)
    }

    pub fn order(&self) -> [LayerKind; 3] {
        if LayerKind::ORDER
            .iter()
            .all(|l| self.layer_order.contains(l))
        {
            self.layer_order
        } else {
            LayerKind::ORDER
        }
    }

    pub fn layers(
        &self,
        has_pronunciation: bool,
        has_translation: bool,
    ) -> impl Iterator<Item = LyricLayer> + '_ {
        let pronunciation =
            has_pronunciation && self.layer_visible[LayerKind::Pronunciation as usize];
        let original = !pronunciation || self.layer_visible[LayerKind::Original as usize];
        let translation = has_translation && self.layer_visible[LayerKind::Translation as usize];
        let lead = if pronunciation && (!original || self.lead == LayerKind::Pronunciation) {
            LayerKind::Pronunciation
        } else {
            LayerKind::Original
        };
        self.order().into_iter().filter_map(move |kind| {
            let i = kind as usize;
            [original, pronunciation, translation][i].then(|| LyricLayer {
                kind,
                size: TEXT_SIZES[self.layer_sizes[i].min(4) as usize],
                lead: kind == lead,
            })
        })
    }

    pub fn split<'a>(&self, name: &'a str) -> Option<(&'a str, &'a str)> {
        if !self.detect_folders || self.separator.trim().is_empty() {
            return None;
        }
        let (folder, title) = name.split_once(&self.separator)?;
        let (folder, title) = (folder.trim(), title.trim());
        (!folder.is_empty() && !title.is_empty()).then_some((folder, title))
    }

    /// Keep server order and identity. Folder detection is a presentation choice,
    /// so changing the separator never writes names or assignments to a server.
    pub fn grouped<'a>(&self, items: &'a [Playlist]) -> Vec<PlaylistRow<'a>> {
        let mut rows = Vec::new();
        let mut folders: HashMap<String, usize> = HashMap::new();
        for p in items {
            if let Some((folder, _)) = self.split(&p.name) {
                let key = folder.to_lowercase();
                let i = *folders.entry(key).or_insert_with(|| {
                    rows.push(PlaylistRow::Folder(folder, 0));
                    rows.len() - 1
                });
                if let PlaylistRow::Folder(_, ref mut count) = rows[i] {
                    *count += 1;
                }
            } else {
                rows.push(PlaylistRow::Playlist(p));
            }
        }
        rows
    }
}

pub enum PlaylistRow<'a> {
    Folder(&'a str, usize),
    Playlist(&'a Playlist),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    Home,
    Swipe,
    Lyrics,
    Separator,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shortcut {
    Favorites,
    Album {
        id: String,
        title: String,
        cover: Option<String>,
    },
    Artist {
        id: String,
        title: String,
        cover: Option<String>,
    },
    Playlist(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_preferences_deserialize_with_original_defaults() {
        let p: Appearance = serde_json::from_str("{}").unwrap();
        assert_eq!(p.shortcut_count(), 8);
        assert_eq!(p.swipe, SwipeAction::AddToQueue);
        assert!(p.haptics && p.podcasts && p.radio && p.audiobooks);
        let mut p: Appearance =
            serde_json::from_str(r#"{"shortcuts":255,"radio":false,"swipe":"playNext"}"#).unwrap();
        assert!(!p.radio && p.podcasts);
        assert_eq!(p.swipe, SwipeAction::PlayNext);
        assert_eq!(p.shortcut_count(), 20);
        p.shortcuts = 3;
        assert_eq!(p.shortcut_count(), 4);
    }

    #[test]
    fn unavailable_layers_always_leave_an_original_to_read() {
        let p = Appearance {
            layer_visible: [false, true, true],
            layer_sizes: [255, 3, 2],
            layer_order: [LayerKind::Translation; 3],
            ..Default::default()
        };
        let shown = p.layers(false, true).collect::<Vec<_>>();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].kind, LayerKind::Original);
        assert!(shown[0].lead && !shown[1].lead);
        assert_eq!(shown[0].size, 30.);
        let shown = p.layers(true, false).collect::<Vec<_>>();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].kind, LayerKind::Pronunciation);
        assert!(shown[0].lead);
    }

    #[test]
    fn folder_detection_keeps_spaces_case_and_first_separator_semantics() {
        let mut prefs = Appearance::default();
        assert!(prefs.split("Rock - 80s").is_none());
        prefs.detect_folders = true;
        let items =
            ["Rock - 80s", "Rock-90s", " rock - 00s - disc 1", "Rock - "].map(|name| Playlist {
                name: name.into(),
                ..Default::default()
            });
        let rows = prefs.grouped(&items);
        assert_eq!(rows.len(), 3);
        assert!(matches!(rows[0], PlaylistRow::Folder("Rock", 2)));
        assert_eq!(prefs.split(&items[2].name), Some(("rock", "00s - disc 1")));
        prefs.separator = "-".into();
        assert_eq!(prefs.split(&items[1].name), Some(("Rock", "90s")));
        prefs.separator = " ".into();
        assert!(prefs.split(&items[0].name).is_none());
    }
}
