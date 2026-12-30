use alloc::{
    borrow::ToOwned,
    collections::VecDeque,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::cmp::Ordering;
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use bevy_platform::collections::HashMap;

/// More files than this are not listed.
const MOST_FILES: usize = 200_000;
/// More folders than this are not read.
pub(super) const MOST_FOLDERS: usize = 20_000;

/// A file in the folder of [`ProjectFiles`](super::ProjectFiles).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    /// The path in the folder, with `/` between its parts.
    pub path: String,
    /// When the file was changed last.
    pub modified: Option<SystemTime>,
    lowercase_name: String,
}

impl ProjectFile {
    fn new(path: String, modified: Option<SystemTime>) -> Self {
        Self {
            lowercase_name: name_of(&path).to_lowercase(),
            path,
            modified,
        }
    }

    /// The name of the file with its extension.
    pub fn name(&self) -> &str {
        name_of(&self.path)
    }

    /// Whether the name contains every word of `search`, which is in lowercase.
    pub(super) fn matches(&self, search: &str) -> bool {
        search
            .split_whitespace()
            .all(|word| self.lowercase_name.contains(word))
    }
}

/// The part of a path after the last `/`.
pub(super) fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The path of the folder that holds `path`. The outermost folder has an empty path.
pub(super) fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ListedFolder {
    pub path: String,
    /// The paths of the folders in it.
    pub folders: Vec<String>,
    pub files: Vec<ProjectFile>,
    /// Why it could not be read.
    pub problem: Option<String>,
}

/// The folders and files below a folder, sorted by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Listing {
    folders: HashMap<String, ListedFolder>,
    pub is_cut_off: bool,
}

impl Listing {
    pub fn folder(&self, path: &str) -> Option<&ListedFolder> {
        self.folders.get(path)
    }

    pub fn file(&self, path: &str) -> Option<&ProjectFile> {
        let mut files = self.folder(folder_of(path))?.files.iter();
        files.find(|file| file.path == path)
    }

    /// The folders with those in them behind each, as far as `is_open` says, and how deep they are.
    pub fn open_folders(&self, is_open: impl Fn(&str) -> bool) -> Vec<(&ListedFolder, usize)> {
        let mut found = Vec::new();
        let mut waiting = Vec::from([("", 0)]);
        while let Some((path, depth)) = waiting.pop() {
            let Some(folder) = self.folder(path) else {
                continue;
            };
            found.push((folder, depth));
            if is_open(path) {
                let inside = folder.folders.iter().rev();
                waiting.extend(inside.map(|folder| (folder.as_str(), depth + 1)));
            }
        }
        found
    }

    /// The files of all folders, those of a folder before those of the folders in it.
    pub fn files(&self) -> impl Iterator<Item = &ProjectFile> {
        let folders = self.open_folders(|_| true).into_iter();
        folders.flat_map(|(folder, _)| &folder.files)
    }

    /// Reads everything below `root`. Hidden files, `.meta` files and links that lead back to a folder
    /// they are in are left out.
    pub fn read(root: &Path) -> Self {
        let mut listing = Self::default();
        let (mut files, mut folders) = (0, 0);
        let above = fs::canonicalize(root).into_iter().collect();
        let mut waiting: VecDeque<(String, PathBuf, Vec<PathBuf>)> =
            VecDeque::from([(String::new(), root.to_owned(), above)]);
        while let Some((path, folder, above)) = waiting.pop_front() {
            let mut listed = ListedFolder {
                path: path.clone(),
                ..Default::default()
            };
            match read_folder(&folder) {
                Ok(entries) => {
                    for entry in entries {
                        let inside = match path.as_str() {
                            "" => entry.name.clone(),
                            path => format!("{path}/{}", entry.name),
                        };
                        if !entry.is_folder {
                            files += 1;
                            if files <= MOST_FILES {
                                listed.files.push(ProjectFile::new(inside, entry.modified));
                            }
                            continue;
                        }
                        let entry_folder = folder.join(&entry.name);
                        let mut above = above.clone();
                        if let Ok(real) = real_folder(&entry_folder, above.last(), &entry) {
                            if above.contains(&real) {
                                continue;
                            }
                            above.push(real);
                        }
                        folders += 1;
                        if folders < MOST_FOLDERS {
                            listed.folders.push(inside.clone());
                            waiting.push_back((inside, entry_folder, above));
                        }
                    }
                }
                Err(error) => listed.problem = Some(error.to_string()),
            }
            listed.folders.sort_by(|a, b| by_name(a, b));
            listed.files.sort_by(|a, b| by_name(&a.path, &b.path));
            listing.folders.insert(path, listed);
        }
        listing.is_cut_off = files > MOST_FILES || folders >= MOST_FOLDERS;
        listing
    }
}

struct Entry {
    name: String,
    is_folder: bool,
    is_link: bool,
    modified: Option<SystemTime>,
}

fn read_folder(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".meta") {
            continue;
        }
        let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
        let metadata = match is_link {
            true => fs::metadata(entry.path()),
            false => entry.metadata(),
        };
        if let Ok(metadata) = metadata {
            entries.push(Entry {
                name,
                is_folder: metadata.is_dir(),
                is_link,
                modified: metadata.modified().ok(),
            });
        }
    }
    Ok(entries)
}

/// The path of a folder without links in it. Only a link has to be looked up on the disk.
fn real_folder(folder: &Path, above: Option<&PathBuf>, entry: &Entry) -> io::Result<PathBuf> {
    match above {
        Some(above) if !entry.is_link => Ok(above.join(&entry.name)),
        _ => fs::canonicalize(folder),
    }
}

/// Orders names without regard to case, and numbers in them by their value.
fn by_name(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (name_of(a), name_of(b));
    while let (Some(x), Some(y)) = (left.chars().next(), right.chars().next()) {
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let (x, rest) = split_number(left);
            left = rest;
            let (y, rest) = split_number(right);
            right = rest;
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        } else {
            left = &left[x.len_utf8()..];
            right = &right[y.len_utf8()..];
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| a.cmp(b))
}

/// Takes the digits off the start of `text`, without leading zeros.
fn split_number(text: &str) -> (&str, &str) {
    let end = text
        .find(|digit: char| !digit.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, rest) = text.split_at(end);
    (number.trim_start_matches('0'), rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sorted_like_a_person_would() {
        let mut names = ["rock10", "Rock2", "rock1", "apple", "rock02", "Zebra"];
        names.sort_by(|a, b| by_name(a, b));
        assert_eq!(
            names,
            ["apple", "rock1", "Rock2", "rock02", "rock10", "Zebra"]
        );
    }
}
