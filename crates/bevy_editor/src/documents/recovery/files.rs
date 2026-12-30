use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use bevy_asset::uuid::Uuid;
use bevy_log::warn;
use serde_json::{json, Value};

use super::{RecoveryBase, RecoveryCopy};

const LOCK: &str = "lock";
const COPY: &str = "copy";
const UNFINISHED: &str = "new";
const MOST_TRIES: usize = 10;

/// The folder with the copies of one run of the editor. It is locked while this exists, and the system
/// frees the lock of a program that crashed.
pub(super) struct RunFolder {
    pub path: PathBuf,
    lock: Option<File>,
}

impl RunFolder {
    /// Makes a new one in `parent`.
    pub fn create(parent: &Path) -> io::Result<Self> {
        for _ in 0..MOST_TRIES {
            let path = parent.join(Uuid::new_v4().simple().to_string());
            fs::create_dir_all(&path)?;
            if let Some(run) = Self::take(path)? {
                return Ok(run);
            }
        }
        Err(io::ErrorKind::ResourceBusy.into())
    }

    /// Takes over the folder at `path`. Returns `None` while another run has it.
    pub fn take(path: PathBuf) -> io::Result<Option<Self>> {
        let file = path.join(LOCK);
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&file)?;
        match lock.try_lock() {
            Ok(()) => Ok(file.exists().then_some(Self {
                path,
                lock: Some(lock),
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    /// Takes over the folders in `parent` that no run has, except those in `known`.
    pub fn take_ended(parent: &Path, known: &[&Path]) -> Vec<Self> {
        let folders = fs::read_dir(parent).into_iter().flatten().flatten();
        let folders = folders
            .map(|folder| folder.path())
            .filter(|path| path.is_dir() && !known.contains(&path.as_path()));
        folders
            .filter_map(|path| match Self::take(path.clone()) {
                Ok(run) => run,
                Err(error) => {
                    warn!("{} cannot be read: {error}", path.display());
                    None
                }
            })
            .collect()
    }

    pub fn exists(&self) -> bool {
        self.path.join(LOCK).exists()
    }

    pub fn file(&self, number: u32) -> PathBuf {
        self.path.join(format!("{number}.{COPY}"))
    }

    pub fn copies(&self) -> Vec<StoredCopy> {
        let files = fs::read_dir(&self.path).into_iter().flatten().flatten();
        let files = files
            .map(|file| file.path())
            .filter(|file| file.extension().is_some_and(|end| end == COPY));
        files
            .filter_map(|file| match StoredCopy::read(file.clone()) {
                Ok(copy) => Some(copy),
                Err(error) => {
                    warn!("{} cannot be read: {error}", file.display());
                    None
                }
            })
            .collect()
    }

    /// Removes the folder if it has no copies. Returns whether it is gone.
    pub fn remove_if_empty(&mut self) -> bool {
        let Ok(files) = fs::read_dir(&self.path) else {
            return true;
        };
        let files = files.flatten().map(|file| file.path()).collect::<Vec<_>>();
        let is_ours = |file: &PathBuf| {
            file.file_name().is_some_and(|name| name == LOCK)
                || file.extension().is_some_and(|end| end == UNFINISHED)
        };
        if !files.iter().all(is_ours) {
            return false;
        }
        for file in files {
            let _ = fs::remove_file(file);
        }
        self.lock = None;
        let _ = fs::remove_dir(&self.path);
        true
    }
}

/// A copy on the disk: one line of JSON, and the text of the document below it.
pub(super) struct StoredCopy {
    pub copy: RecoveryCopy,
    /// The [`hash`] of what was saved when the copy was made.
    pub saved: Option<u64>,
    pub file: PathBuf,
}

impl StoredCopy {
    fn read(file: PathBuf) -> io::Result<Self> {
        let mut line = String::new();
        BufReader::new(File::open(&file)?).read_line(&mut line)?;
        let header: Value = serde_json::from_str(&line)?;
        let text = |key: &str| header[key].as_str().map(str::to_string);
        let (Some(kind), Some(name)) = (text("kind"), text("name")) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let run = file.parent().and_then(Path::file_name).unwrap_or_default();
        let number = file.file_stem().unwrap_or_default();
        let id = format!("{}/{}", run.to_string_lossy(), number.to_string_lossy());
        Ok(Self {
            copy: RecoveryCopy {
                id,
                kind,
                name,
                location: text("location").unwrap_or_default(),
                made: header["made"].as_u64().unwrap_or_default(),
                base: RecoveryBase::Unsaved,
            },
            saved: header["saved"].as_u64(),
            file,
        })
    }

    pub fn text(&self) -> io::Result<String> {
        let mut file = BufReader::new(File::open(&self.file)?);
        file.skip_until(b'\n')?;
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        Ok(text)
    }
}

/// What is written above the text of a copy.
pub(super) struct Header {
    pub kind: &'static str,
    pub name: String,
    pub location: String,
}

/// Writes a copy next to `file` and moves it there.
pub(super) fn write_copy(
    file: &Path,
    header: &Header,
    saved: Option<&[u8]>,
    text: &str,
) -> io::Result<()> {
    let header = json!({
        "kind": header.kind,
        "name": header.name,
        "location": header.location,
        "made": seconds_now(),
        "saved": saved.map(hash),
    });
    let unfinished = file.with_extension(UNFINISHED);
    let write = || {
        let mut new = File::create(&unfinished)?;
        new.write_all(format!("{header}\n").as_bytes())?;
        new.write_all(text.as_bytes())?;
        new.sync_all()
    };
    let written = write().and_then(|()| fs::rename(&unfinished, file));
    if written.is_err() {
        let _ = fs::remove_file(&unfinished);
    }
    written
}

pub(super) fn seconds_now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map(|now| now.as_secs()).unwrap_or_default()
}

/// The 64 bit FNV-1a hash, which is the same in every version of the program.
pub(super) fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
