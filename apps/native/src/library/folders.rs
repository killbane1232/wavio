use super::Library;
use crate::backend::Track;
use crate::queue::MAX_TRACKS;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub parent: String,
    pub children: Vec<usize>,
    direct: Vec<usize>,
    recursive: Vec<usize>,
}

impl Folder {
    pub fn count(&self) -> usize {
        self.recursive.len()
    }

    pub fn direct(&self, tracks: &[Track]) -> Vec<Track> {
        self.direct
            .iter()
            .filter_map(|&i| tracks.get(i).cloned())
            .collect()
    }

    pub fn play_list(&self, tracks: &[Track], shuffle: bool) -> Vec<Track> {
        let n = self.count().min(MAX_TRACKS);
        if shuffle {
            let positions = rand::seq::index::sample(&mut rand::thread_rng(), self.count(), n);
            positions
                .into_iter()
                .map(|pos| tracks[self.recursive[pos]].clone())
                .collect()
        } else {
            self.recursive
                .iter()
                .take(n)
                .map(|&i| tracks[i].clone())
                .collect()
        }
    }
}

pub struct FolderIndex {
    pub folders: Vec<Folder>,
    ids: HashMap<String, usize>,
}

impl FolderIndex {
    pub fn lookup(&self, id: &str) -> Option<&Folder> {
        self.ids.get(id).map(|&i| &self.folders[i])
    }
}

impl Library {
    pub fn folder_index(&self, tracks: &[Track]) -> FolderIndex {
        let mut folders = vec![Folder::default()];
        let mut positions = HashMap::<PathBuf, usize>::new();
        for (i, t) in tracks.iter().enumerate() {
            let Some(path) = self.source.parse_id(&t.id, "local-track:") else {
                continue;
            };
            let mut parent = 0;
            let mut key = PathBuf::new();
            folders[0].recursive.push(i);
            for name in path.parent().unwrap_or(Path::new("")).iter() {
                key.push(name);
                let child = if let Some(&j) = positions.get(&key) {
                    j
                } else {
                    let j = folders.len();
                    let mut digest = Sha256::new();
                    digest.update(self.scope.as_bytes());
                    digest.update([0]);
                    digest.update(key.as_os_str().as_encoded_bytes());
                    let breadcrumb = key
                        .parent()
                        .unwrap_or(Path::new(""))
                        .iter()
                        .map(|s| s.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(" / ");
                    folders.push(Folder {
                        id: format!("{:x}", digest.finalize()),
                        name: name.to_string_lossy().into_owned(),
                        parent: breadcrumb,
                        ..Default::default()
                    });
                    positions.insert(key.clone(), j);
                    folders[parent].children.push(j);
                    j
                };
                folders[child].recursive.push(i);
                parent = child;
            }
            folders[parent].direct.push(i);
        }
        let ids = folders
            .iter()
            .enumerate()
            .map(|(i, f)| (f.id.clone(), i))
            .collect();
        for i in 0..folders.len() {
            let mut children = std::mem::take(&mut folders[i].children);
            children.sort_by_cached_key(|&j| folders[j].name.to_lowercase());
            folders[i].children = children;
        }
        FolderIndex { folders, ids }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn folders_are_indexed_from_the_active_snapshot_and_scoped_by_root() {
        let root = tempfile::tempdir().unwrap();
        let music = root.path().join("Music");
        for name in ["A/Same/1.mp3", "A/2.flac", "B/Same/3.mp3", "4.opus"] {
            let p = music.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, []).unwrap();
        }
        let library = Library::local(root.path(), &music);
        let tracks = library.scan().unwrap();
        fs::rename(&music, root.path().join("moved")).unwrap();
        let index = library.folder_index(&tracks);
        let top = index.lookup("").unwrap();
        assert_eq!(top.count(), 4);
        assert_eq!(top.direct(&tracks).len(), 1);
        assert_eq!(top.children.len(), 2);
        let a = &index.folders[top.children[0]];
        let b = &index.folders[top.children[1]];
        assert_eq!(a.name, "A");
        assert_eq!(a.count(), 2);
        assert_eq!(a.direct(&tracks).len(), 1);
        assert_eq!(a.play_list(&tracks, true).len(), 2);
        assert_eq!(a.play_list(&tracks, false).len(), 2);
        let aa = &index.folders[a.children[0]];
        let bb = &index.folders[b.children[0]];
        assert_eq!(aa.name, bb.name);
        assert_ne!(aa.id, bb.id);
        assert_eq!(aa.parent, "A");
        assert_eq!(index.lookup(&bb.id).unwrap().parent, "B");
        let other = Library::local(root.path(), root.path().join("moved")).folder_index(&tracks);
        assert!(other.lookup(&aa.id).is_none());
        assert_eq!(other.lookup("").unwrap().count(), 0);
    }
}
