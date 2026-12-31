use alloc::{format, vec::Vec};
use core::time::Duration;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    time::SystemTime,
};

const LOCK: &str = "lock";
const NEW: &str = "new";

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
        let _ = lock.lock_shared();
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
        let folder = path.parent().unwrap_or(&self.folder);
        create_private_folder(folder)?;
        let (new, mut file) = create_new_file(folder)?;
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        written
            .and_then(|()| fs::rename(&new, path))
            .inspect_err(|_| _ = fs::remove_file(&new))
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

fn lock_file(folder: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK))
}

/// Creates a file with a name of its own. An existing file or link is never opened.
fn create_new_file(folder: &Path) -> io::Result<(PathBuf, File)> {
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let time = time.unwrap_or_default().as_nanos();
    let path = folder.join(format!("{}-{time}.{NEW}", process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&path)?;
    Ok((path, file))
}

/// Creates a folder that only this user can use, or makes an existing one of this user so.
fn create_private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let refused = |reason: &str| Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        let found = fs::symlink_metadata(folder)?;
        if !found.is_dir() {
            return refused("it is a link");
        }
        let (path, file) = create_new_file(folder)?;
        let own = file.metadata();
        fs::remove_file(path)?;
        if own?.uid() != found.uid() {
            return refused("it belongs to another user");
        }
        if found.mode() & 0o077 != 0 {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Whether `path` is a file, and not a link, that only the owner of `folder` can write.
fn is_own_file(path: &Path, folder: &Path) -> io::Result<bool> {
    let file = fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let owner = fs::symlink_metadata(folder)?.uid();
        if file.uid() != owner || file.mode() & 0o022 != 0 {
            return Ok(false);
        }
    }
    #[cfg(not(unix))]
    let _ = folder;
    Ok(file.is_file())
}
