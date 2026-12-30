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
/// The file that marks a folder as a cache of a tool, such as the one cargo builds into.
const CACHE_MARK: &str = "CACHEDIR.TAG";
/// More folders than this are not read.
pub(super) const MOST_FOLDERS: usize = 20_000;

/// The path of the project folder. Paths of everything outside the asset folder start with it.
pub(super) const PROJECT: &str = "/";

/// A file of [`ProjectFiles`](super::ProjectFiles).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFile {
    /// The path in the asset folder, with `/` between its parts. For a file outside of the asset folder
    /// it is the path in the project folder with a `/` before it, which no asset has.
    pub path: String,
    /// When the file was changed last.
    pub modified: Option<SystemTime>,
    lowercase_name: String,
}

impl ProjectFile {
    pub(super) fn new(path: String, modified: Option<SystemTime>) -> Self {
        Self {
            lowercase_name: name_of(&path).to_lowercase(),
            path,
            modified,
        }
    }

    /// The path in the asset folder. `None` for a file that is not in it.
    pub fn asset_path(&self) -> Option<&str> {
        is_asset(&self.path).then_some(self.path.as_str())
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

/// The path of the folder that holds `path`. The asset folder has an empty path.
pub(super) fn folder_of(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => PROJECT,
        Some((folder, _)) => folder,
        None => "",
    }
}

pub(super) fn is_asset(path: &str) -> bool {
    !path.starts_with(PROJECT)
}

/// The path of `name` in the folder at `folder`.
fn inside(folder: &str, name: &str) -> String {
    match folder {
        "" => name.to_owned(),
        PROJECT => format!("{PROJECT}{name}"),
        folder => format!("{folder}/{name}"),
    }
}

/// The folder with everything of the project.
#[derive(Clone, Debug)]
pub(super) struct ProjectFolder {
    pub folder: PathBuf,
    pub name: String,
    /// The path of the folder that holds the asset folder.
    pub above_assets: String,
}

impl ProjectFolder {
    /// `None` if `folder` is the asset folder itself. An asset folder that is somewhere else is shown as
    /// if it was in `folder`.
    pub fn new(folder: &Path, assets: &Path) -> Option<Self> {
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let within = match assets.strip_prefix(folder) {
            Ok(within) => within.to_owned(),
            Err(_) => {
                let real = real(assets).strip_prefix(real(folder)).map(Path::to_owned);
                real.unwrap_or_else(|_| "assets".into())
            }
        };
        let mut above = PROJECT.to_owned();
        for part in within.parent()? {
            above = inside(&above, part.to_str()?);
        }
        let own = real(folder);
        let name = own.file_name().unwrap_or(own.as_os_str());
        Some(Self {
            folder: folder.to_owned(),
            name: name.to_string_lossy().into_owned(),
            above_assets: above,
        })
    }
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

/// The asset folder and what is in it, and the rest of the project if that was read too. Everything is
/// sorted by name.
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

    /// Whether more than the asset folder was read.
    pub fn has_project(&self) -> bool {
        self.folders.contains_key(PROJECT)
    }

    /// The folder at `root` and those in it behind each, as far as `is_open` says, and how deep they are.
    pub fn open_folders<'a>(
        &'a self,
        root: &'a str,
        is_open: impl Fn(&str) -> bool,
    ) -> Vec<(&'a ListedFolder, usize)> {
        let mut found = Vec::new();
        let mut waiting = Vec::from([(root, 0)]);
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

    /// The files of all folders below `root`, those of a folder before those of the folders in it.
    pub fn files<'a>(&'a self, root: &'a str) -> impl Iterator<Item = &'a ProjectFile> {
        let folders = self.open_folders(root, |_| true).into_iter();
        folders.flat_map(|(folder, _)| &folder.files)
    }

    /// Reads everything below the folder `assets`, and then the rest of `project`. Hidden files, `.meta`
    /// files, the folders in `skipped` and links that lead back to a folder they are in are left out.
    /// Outside of `assets`, links to folders and the folders that a tool marked as its cache are too.
    pub fn read(assets: &Path, project: Option<&ProjectFolder>, skipped: &[PathBuf]) -> Self {
        let skipped = skipped
            .iter()
            .filter_map(|path| fs::canonicalize(path).ok());
        let skipped = skipped.collect::<Vec<_>>();
        let mut listing = Self::default();
        let mut count = Count::default();
        listing.read_below("", assets, &skipped, &mut count, None);
        if let Some(project) = project {
            listing.read_below(PROJECT, &project.folder, &skipped, &mut count, Some(assets));
            let asset_name = name_of(&assets.to_string_lossy()).to_owned();
            if let Some(above) = listing.folders.get_mut(&project.above_assets) {
                above.folders.push(String::new());
                above.folders.sort_by(|a, b| {
                    let [a, b] = [a, b].map(|path| match path.as_str() {
                        "" => asset_name.as_str(),
                        path => path,
                    });
                    by_name(a, b)
                });
            }
        }
        listing.is_cut_off = count.files > MOST_FILES || count.folders >= MOST_FOLDERS;
        listing
    }

    /// `assets` is given for what is outside of it.
    fn read_below(
        &mut self,
        root: &str,
        folder: &Path,
        skipped: &[PathBuf],
        count: &mut Count,
        assets: Option<&Path>,
    ) {
        let real_assets = assets.and_then(|assets| fs::canonicalize(assets).ok());
        let above = fs::canonicalize(folder).into_iter().collect();
        let mut waiting: VecDeque<(String, PathBuf, Vec<PathBuf>)> =
            VecDeque::from([(root.to_owned(), folder.to_owned(), above)]);
        while let Some((path, folder, above)) = waiting.pop_front() {
            let mut listed = ListedFolder {
                path: path.clone(),
                ..Default::default()
            };
            match read_folder(&folder) {
                Ok(entries) => {
                    for entry in entries {
                        let inside = inside(&path, &entry.name);
                        if !entry.is_folder {
                            count.files += 1;
                            if count.files <= MOST_FILES {
                                listed.files.push(ProjectFile::new(inside, entry.modified));
                            }
                            continue;
                        }
                        let entry_folder = folder.join(&entry.name);
                        let is_outside = assets.is_some();
                        if is_outside && (entry.is_link || entry_folder.join(CACHE_MARK).exists()) {
                            continue;
                        }
                        let mut above = above.clone();
                        if let Ok(real) = real_folder(&entry_folder, above.last(), &entry) {
                            if above.contains(&real)
                                || skipped.contains(&real)
                                || real_assets.as_ref() == Some(&real)
                            {
                                continue;
                            }
                            above.push(real);
                        }
                        count.folders += 1;
                        if count.folders < MOST_FOLDERS {
                            listed.folders.push(inside.clone());
                            waiting.push_back((inside, entry_folder, above));
                        }
                    }
                }
                Err(error) => listed.problem = Some(error.to_string()),
            }
            listed.folders.sort_by(|a, b| by_name(a, b));
            listed.files.sort_by(|a, b| by_name(&a.path, &b.path));
            self.folders.insert(path, listed);
        }
    }
}

/// How many files and folders were found.
#[derive(Default)]
struct Count {
    files: usize,
    folders: usize,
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
