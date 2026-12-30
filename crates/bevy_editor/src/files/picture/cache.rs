use alloc::{format, vec::Vec};
use core::{
    hash::{Hash, Hasher},
    time::Duration,
};
use std::{
    fs::{self, File},
    hash::DefaultHasher,
    io::{self, Cursor, Read},
    path::{Path, PathBuf},
    process,
    time::{SystemTime, UNIX_EPOCH},
};

use image::{ImageFormat, RgbaImage};

use super::shrink::SIZE;

/// Goes up when pictures of the same file look different than before.
const LOOK: u32 = 1;
/// The most files that are kept on the disk.
pub(super) const MOST_FILES: usize = 10_000;
/// A file with more bytes is not one of a picture.
const LONGEST: u64 = SIZE.x as u64 * SIZE.y as u64 * 8;
/// The bytes behind the picture in a file.
const MARK: usize = size_of::<u64>();

/// A number that changes with the files a picture is made of.
pub(super) type Stamp = u64;

/// The files a picture is made of, as they are on the disk now.
pub(super) struct Sources {
    pub stamp: Stamp,
    /// The size of all of them.
    pub bytes: u64,
    /// How long ago the last of them was written.
    pub age: Duration,
}

/// Looks up `file` and the files it uses. `None` if `file` is not there.
pub(super) fn look_up(file: &Path, used: &[PathBuf], version: u32) -> Option<Sources> {
    fs::metadata(file).ok()?;
    let mut hasher = DefaultHasher::new();
    (LOOK, version).hash(&mut hasher);
    let (mut bytes, mut last) = (0_u64, UNIX_EPOCH);
    for file in [file].into_iter().chain(used.iter().map(PathBuf::as_path)) {
        file.hash(&mut hasher);
        let metadata = fs::metadata(file).ok();
        let modified = metadata.as_ref().and_then(|file| file.modified().ok());
        let length = metadata.map(|file| file.len());
        (length, modified).hash(&mut hasher);
        bytes = length.unwrap_or_default().saturating_add(bytes);
        last = last.max(modified.unwrap_or(UNIX_EPOCH));
    }
    Some(Sources {
        stamp: hasher.finish(),
        bytes,
        age: SystemTime::now()
            .duration_since(last)
            .unwrap_or(Duration::MAX),
    })
}

/// Where the picture of the file at `path` is kept. The file is a PNG with the [`Stamp`] behind it.
fn place(folder: &Path, path: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    folder.join(format!("{:016x}.png", hasher.finish()))
}

pub(super) fn read(folder: &Path, path: &str, stamp: Stamp) -> Option<RgbaImage> {
    let file = File::open(place(folder, path)).ok()?;
    let mut bytes = Vec::new();
    file.take(LONGEST).read_to_end(&mut bytes).ok()?;
    let (png, mark) = bytes.split_last_chunk::<MARK>()?;
    if *mark != stamp.to_le_bytes() {
        return None;
    }
    let picture = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?;
    let is_whole = picture.width() == SIZE.x && picture.height() == SIZE.y;
    is_whole.then(|| picture.into_rgba8())
}

/// Takes the place of an older picture of the same file.
pub(super) fn write(
    folder: &Path,
    path: &str,
    stamp: Stamp,
    picture: &RgbaImage,
) -> io::Result<()> {
    let mut bytes = Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, ImageFormat::Png)
        .map_err(io::Error::other)?;
    let mut bytes = bytes.into_inner();
    bytes.extend(stamp.to_le_bytes());
    fs::create_dir_all(folder)?;
    let place = place(folder, path);
    let part = place.with_extension(format!("{}.part", process::id()));
    fs::write(&part, bytes)?;
    fs::rename(&part, &place).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })
}

/// Whether the name of `file` is one that [`write`] gives.
fn is_own(file: &Path) -> bool {
    let name = file.file_name().and_then(|name| name.to_str());
    let digits = name.and_then(|name| name.split_once('.'));
    digits.is_some_and(|(digits, _)| {
        digits.len() == 16 && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
    })
}

/// Removes the pictures that were written first until there are at most `most`, and what an editor that
/// was stopped left behind.
pub(super) fn tidy(folder: &Path, most: usize) {
    const LONG_AGO: Duration = Duration::from_secs(3600);
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let mut pictures = Vec::new();
    for entry in entries.flatten() {
        let file = entry.path();
        if !is_own(&file) {
            continue;
        }
        let written = entry.metadata().and_then(|file| file.modified());
        let written = written.unwrap_or(UNIX_EPOCH);
        match file.extension().and_then(|extension| extension.to_str()) {
            Some("png") => pictures.push((written, file)),
            Some("part") if written.elapsed().is_ok_and(|age| age > LONG_AGO) => {
                let _ = fs::remove_file(file);
            }
            _ => {}
        }
    }
    if let Some(extra) = pictures.len().checked_sub(most) {
        pictures.sort();
        for (_, file) in pictures.drain(..extra) {
            let _ = fs::remove_file(file);
        }
    }
}
