use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::time::Duration;
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    time::Instant,
};

use bevy_app::{App, AppExit, Last, Plugin};
use bevy_ecs::{
    message::MessageReader,
    resource::Resource,
    system::{Commands, Local, ResMut},
};
use serde::{Deserialize, Serialize};

use crate::{
    folder::{create_new_file, create_private_folder},
    store::STARTS,
    ExtensionId, ExtensionStore,
};

const NOTE: &str = "json";

/// How many frames the editor has to run before a single end no longer blames its extensions.
pub(crate) const FRAMES: u32 = 10;

/// How long the editor runs after these frames before its extensions count as started.
const WATCHED: Duration = Duration::from_secs(10);

/// The note about the extensions that are starting in this editor.
///
/// The note is a file that this process keeps locked. One that is not locked is left over from an editor
/// that ended while it started.
///
/// An end while the extensions are loaded or in the first frames blames them at once. In the seconds after
/// that, the user could also have ended the editor by force, so only a second such end in a row does.
#[derive(Resource, Debug)]
pub struct ExtensionStart {
    path: PathBuf,
    file: File,
    store: ExtensionStore,
    note: Note,
    pub(crate) watched: Duration,
}

/// What the file of an [`ExtensionStart`] says.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Note {
    /// The extensions to blame if the editor ends.
    pub(crate) suspects: Vec<ExtensionId>,
    /// Whether the first frames are over.
    pub(crate) runs: bool,
}

impl ExtensionStore {
    /// Reads the notes that are left over, and begins one for this editor. The extensions in the old notes
    /// get the obstacle [`EndedEditor`](crate::ExtensionObstacle::EndedEditor).
    ///
    /// Insert the result into the app before extensions are loaded. The note is removed when the app has
    /// run for some seconds.
    pub fn start(&self) -> io::Result<ExtensionStart> {
        let _lock = self.lock()?;
        let folder = self.packages().join(STARTS);
        create_private_folder(&folder)?;
        let mut notes = Vec::new();
        let mut left = Vec::new();
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let Ok(mut file) = File::open(&path) else {
                continue;
            };
            if matches!(file.try_lock(), Err(TryLockError::WouldBlock)) {
                continue;
            }
            let mut text = String::new();
            let _ = file.read_to_string(&mut text);
            let line = text.lines().next().unwrap_or_default();
            notes.extend(serde_json::from_str::<Note>(line));
            left.push(path);
        }
        self.blame(notes)?;
        for path in left {
            let _ = fs::remove_file(path);
        }
        let (path, file) = create_new_file(&folder, NOTE)?;
        let _ = file.try_lock();
        Ok(ExtensionStart {
            path,
            file,
            store: self.clone(),
            note: Note::default(),
            watched: WATCHED,
        })
    }
}

impl ExtensionStart {
    #[cfg(test)]
    pub(crate) fn read_only(store: &ExtensionStore, path: &std::path::Path) -> Self {
        Self {
            path: path.to_owned(),
            file: File::open(path).unwrap(),
            store: store.clone(),
            note: Note::default(),
            watched: WATCHED,
        }
    }

    /// Notes that one of `suspects` is to blame if the editor ends now.
    pub(crate) fn suspect(&mut self, suspects: &[ExtensionId]) -> io::Result<()> {
        self.write(Note {
            suspects: suspects.to_vec(),
            runs: false,
        })
    }

    /// Notes that the first frames are over.
    pub(crate) fn run(&mut self) -> io::Result<()> {
        self.write(Note {
            runs: true,
            ..self.note.clone()
        })
    }

    fn write(&mut self, note: Note) -> io::Result<()> {
        let text = serde_json::to_string(&note);
        let mut text = text.map_err(|error| io::Error::other(error.to_string()))?;
        text.push('\n');
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(text.as_bytes())?;
        self.file.set_len(text.len() as u64)?;
        self.file.sync_all()?;
        self.note = note;
        Ok(())
    }

    /// Removes the note, because the extensions have started.
    pub(crate) fn finish(&self) {
        let _ = fs::remove_file(&self.path);
        let _ = self.store.acquit(&self.note.suspects);
    }
}

/// Notes who is to blame if the editor ends while the plugins that were added after this one are finished
/// or cleaned up.
pub(crate) struct Suspects(pub(crate) Vec<ExtensionId>);

impl Suspects {
    fn note(&self, app: &mut App) {
        if let Some(mut start) = app.world_mut().get_resource_mut::<ExtensionStart>() {
            let _ = start.suspect(&self.0);
        }
    }
}

impl Plugin for Suspects {
    fn build(&self, _: &mut App) {}

    fn finish(&self, app: &mut App) {
        self.note(app);
    }

    fn cleanup(&self, app: &mut App) {
        self.note(app);
    }

    fn is_unique(&self) -> bool {
        false
    }
}

/// Removes the note when the editor has run for some time or ends by itself.
fn end_start(
    start: Option<ResMut<ExtensionStart>>,
    mut exits: MessageReader<AppExit>,
    mut frames: Local<u32>,
    mut runs_since: Local<Option<Instant>>,
    mut commands: Commands,
) {
    let Some(mut start) = start else {
        return;
    };
    *frames += 1;
    if *frames == FRAMES {
        *runs_since = Some(Instant::now());
        let _ = start.run();
    }
    let has_started = runs_since.is_some_and(|since| since.elapsed() >= start.watched);
    if has_started || exits.read().next().is_some() {
        start.finish();
        commands.remove_resource::<ExtensionStart>();
    }
}

pub(crate) fn add_systems(app: &mut App) {
    app.add_systems(Last, end_start);
}
