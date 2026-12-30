//! Finds, reads and writes the scene files of the project.

use bevy::prelude::*;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Component as PathPart, Path, PathBuf},
    process,
    time::{Duration, SystemTime},
};

use crate::{project::Project, types::Problem};

/// Within this time after a change, another one can leave the time and size of a file as they are.
const UNSETTLED: Duration = Duration::from_secs(2);
const MOST_LINKS: usize = 40;

/// The time and size of a file, to notice that it was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp(Option<(SystemTime, u64)>);

impl Stamp {
    /// Reads the stamp of `file`, which can be missing.
    pub fn of(file: &Path) -> Self {
        let metadata = fs::metadata(file).ok();
        Self(metadata.and_then(|file| Some((file.modified().ok()?, file.len()))))
    }

    /// Whether a file with this stamp again is sure to be the same.
    pub fn is_settled(&self) -> bool {
        self.0.is_none_or(|(changed, _)| {
            let age = changed.elapsed();
            age.is_ok_and(|age| age > UNSETTLED)
        })
    }
}

/// Writes a new file next to `file` and moves it there, so that a failure leaves the old one whole.
/// The permissions stay, and a link still leads to the file afterwards.
pub fn replace_file(file: &Path, text: &str) -> io::Result<()> {
    let mut file = file.to_owned();
    for _ in 0..MOST_LINKS {
        let Ok(target) = fs::read_link(&file) else {
            break;
        };
        file = file.parent().unwrap_or(Path::new("")).join(target);
    }
    let permissions = match OpenOptions::new().write(true).open(&file) {
        Ok(old) => Some(old.metadata()?.permissions()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let (path, mut new) = create_beside(&file)?;
    let write = || {
        if let Some(permissions) = permissions {
            new.set_permissions(permissions)?;
        }
        new.write_all(text.as_bytes())?;
        new.sync_all()
    };
    let written = write();
    drop(new);
    let written = written.and_then(|()| fs::rename(&path, &file));
    if written.is_err() {
        let _ = fs::remove_file(&path);
    }
    written
}

fn create_beside(file: &Path) -> io::Result<(PathBuf, File)> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut number = 0;
    loop {
        let path = file.with_file_name(format!(".{name}.{}-{number}.new", process::id()));
        match File::create_new(&path) {
            Ok(new) => return Ok((path, new)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && number < 100 => {
                number += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Whether both paths lead to the same file.
pub fn is_same_file(first: &Path, second: &Path) -> bool {
    first == second
        || fs::canonicalize(first)
            .is_ok_and(|first| fs::canonicalize(second).is_ok_and(|second| first == second))
}

/// Whether `file`, which can be missing, is in `folder` once all links are followed.
pub fn is_inside(file: &Path, folder: &Path) -> bool {
    let existing = file
        .ancestors()
        .find(|path| path.symlink_metadata().is_ok());
    let real = existing.and_then(|path| fs::canonicalize(path).ok());
    let folder = fs::canonicalize(folder);
    real.is_some_and(|real| folder.is_ok_and(|folder| real.starts_with(folder)))
}

/// The path in the asset folder with `/` between its parts, and the file it stands for.
pub fn asset_file(world: &World, path: &str) -> Result<(String, PathBuf), Problem> {
    let assets = world.resource::<Project>().assets();
    let inside = Path::new(path)
        .strip_prefix(&assets)
        .unwrap_or(Path::new(path));
    let parts = inside
        .components()
        .filter(|part| *part != PathPart::CurDir)
        .map(|part| match part {
            PathPart::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .filter(|parts| !parts.is_empty())
        .ok_or_else(|| {
            let assets = assets.display();
            Problem::new(
                format!("{path} is not a file of the project"),
                format!("Scenes are opened from {assets}"),
            )
        })?;
    Ok((parts.join("/"), assets.join(inside)))
}

/// The paths of the scene files below `assets`, sorted.
pub fn scene_files(assets: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![assets.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "bsn")
                && let Ok(inside) = path.strip_prefix(assets)
            {
                let parts = inside.iter().map(|part| part.to_string_lossy());
                files.push(parts.collect::<Vec<_>>().join("/"));
            }
        }
    }
    files.sort();
    files
}
