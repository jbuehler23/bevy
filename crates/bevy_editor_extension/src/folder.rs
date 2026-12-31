//! Files that no other user of the computer can change.

use alloc::{format, vec::Vec};
use core::time::Duration;
use std::{
    fs::{self, DirBuilder, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    process, thread,
    time::{Instant, SystemTime},
};

pub(crate) const LOCK: &str = "lock";
pub(crate) const NEW: &str = "new";

/// How long to wait for another program that has locked a folder.
const PATIENCE: Duration = Duration::from_secs(2);

/// Writes a file in place of the one that is there. Another program sees either of the two and never a
/// part of one.
pub fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new(""));
    let (new, mut file) = create_new_file(folder, NEW)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    written
        .and_then(|()| fs::rename(&new, path))
        .inspect_err(|_| _ = fs::remove_file(&new))
}

/// Opens the file in `folder` that is locked while its content changes.
pub(crate) fn lock_file(folder: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(LOCK))
}

/// Creates the private folder `folder` and keeps other programs that call this from changing it while the
/// file exists.
pub fn lock_folder(folder: &Path) -> io::Result<File> {
    create_private_folder(folder)?;
    let lock = lock_file(folder)?;
    wait_for_lock(|| lock.try_lock())?;
    Ok(lock)
}

/// Tries to lock a file for some time. Nothing is locked where the system has no locks.
pub(crate) fn wait_for_lock(try_lock: impl Fn() -> Result<(), TryLockError>) -> io::Result<()> {
    let start = Instant::now();
    while matches!(try_lock(), Err(TryLockError::WouldBlock)) {
        if start.elapsed() >= PATIENCE {
            let error = "another program has locked the folder for too long";
            return Err(io::Error::new(io::ErrorKind::TimedOut, error));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

/// Reads the file `name` in `folder`. There is none if another user could have changed it.
pub fn read_own_file(folder: &Path, name: &str) -> Option<Vec<u8>> {
    is_private(folder).ok().filter(|exists| *exists)?;
    fs::read(folder.join(name)).ok()
}

/// Whether the folder exists. It is an error if another user can change what is in it.
pub(crate) fn is_private(folder: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
        Ok(_) => create_private_folder(folder).map(|()| true),
    }
}

/// Creates a file with a name of its own that ends with `extension`. An existing file or link is never
/// opened.
pub(crate) fn create_new_file(folder: &Path, extension: &str) -> io::Result<(PathBuf, File)> {
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let time = time.unwrap_or_default().as_nanos();
    let path = folder.join(format!("{}-{time}.{extension}", process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(&path)?;
    Ok((path, file))
}

/// Creates a folder that only this user can use, or makes an existing one of this user so.
pub(crate) fn create_private_folder(folder: &Path) -> io::Result<()> {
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
        let (path, file) = create_new_file(folder, NEW)?;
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
pub(crate) fn is_own_file(path: &Path, folder: &Path) -> io::Result<bool> {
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
