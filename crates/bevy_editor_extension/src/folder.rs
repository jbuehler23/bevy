//! Files that no other user of the computer can change.

use alloc::format;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    time::SystemTime,
};

pub(crate) const LOCK: &str = "lock";
pub(crate) const NEW: &str = "new";

/// Writes a file in place of the one that is there. Another program sees either of the two and never a
/// part of one.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
