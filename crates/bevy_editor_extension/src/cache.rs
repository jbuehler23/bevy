use alloc::vec::Vec;
use core::time::Duration;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::folder::{
    create_private_folder, is_own_file, lock_file, wait_for_lock, write_file, LOCK, NEW,
};

/// A folder with unpacked libraries that only this user can change. Each library is in a folder that is
/// named by its checksum. Nothing is removed from it while this exists, and never where files cannot be
/// locked.
pub(crate) struct Cache {
    folder: PathBuf,
    _lock: File,
}

impl Cache {
    /// Opens the cache in `folder` and creates it when it is missing.
    pub(crate) fn open(folder: &Path) -> io::Result<Self> {
        create_private_folder(folder)?;
        let lock = lock_file(folder)?;
        wait_for_lock(|| lock.try_lock_shared())?;
        Ok(Self {
            folder: folder.to_owned(),
            _lock: lock,
        })
    }

    /// The place of the file `name` with this checksum.
    pub(crate) fn path(&self, checksum: &str, name: &str) -> PathBuf {
        self.folder.join(checksum).join(name)
    }

    /// Reads a file that only this user could have written, and notes that it is used.
    pub(crate) fn read(&self, path: &Path) -> Option<Vec<u8>> {
        let folder = path.parent()?;
        if !folder.exists() {
            return None;
        }
        create_private_folder(folder).ok()?;
        if !is_own_file(path, folder).ok()? {
            return None;
        }
        if let Ok(folder) = File::open(folder) {
            let _ = folder.set_modified(SystemTime::now());
        }
        fs::read(path).ok()
    }

    /// Writes a file in place of the one that is there.
    pub(crate) fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        create_private_folder(path.parent().unwrap_or(&self.folder))?;
        write_file(path, bytes)
    }
}

/// Removes libraries that were not used for the time `unused`, and files that were not written to the
/// end. Does nothing while another editor loads extensions.
pub(crate) fn clean(folder: &Path, unused: Duration) {
    let lock = OpenOptions::new().write(true).open(folder.join(LOCK));
    let Some(_lock) = lock.ok().filter(|lock| lock.try_lock().is_ok()) else {
        return;
    };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_folder || !name.to_str().is_some_and(is_checksum) {
            continue;
        }
        let used = entry.metadata().and_then(|metadata| metadata.modified());
        let age = used.ok().and_then(|used| used.elapsed().ok());
        if age.is_some_and(|age| age >= unused) {
            let _ = fs::remove_dir_all(entry.path());
            continue;
        }
        for file in fs::read_dir(entry.path()).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|end| end == NEW) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

/// Whether `text` is a hash as this crate writes it.
pub(crate) fn is_checksum(text: &str) -> bool {
    let is_digit = |character: char| matches!(character, '0'..='9' | 'a'..='f');
    text.len() == 64 && text.chars().all(is_digit)
}
