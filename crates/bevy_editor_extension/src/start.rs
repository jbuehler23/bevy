use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

use bevy_app::{App, AppExit, Last, Plugin};
use bevy_ecs::{
    message::MessageReader,
    resource::Resource,
    system::{Commands, Local, ResMut},
};

use crate::{
    folder::{create_new_file, create_private_folder},
    store::STARTS,
    ExtensionId, ExtensionStore,
};

const NOTE: &str = "json";

/// How many frames the editor has to run before its extensions count as started.
const FRAMES: u32 = 10;

/// The note about the extensions that are starting in this editor.
///
/// The note is a file that this process keeps locked. One that is not locked is left over from an editor
/// that ended while it started.
#[derive(Resource, Debug)]
pub struct ExtensionStart {
    path: PathBuf,
    file: File,
    ended: Vec<ExtensionId>,
}

impl ExtensionStore {
    /// Reads the notes that are left over, and begins one for this editor. The extensions in the old notes
    /// get the obstacle [`EndedEditor`](crate::ExtensionObstacle::EndedEditor).
    ///
    /// Insert the result into the app before extensions are loaded. The note is removed after the first
    /// frames of the app.
    pub fn start(&self) -> io::Result<ExtensionStart> {
        let _lock = self.lock()?;
        let folder = self.packages().join(STARTS);
        create_private_folder(&folder)?;
        let mut ended = Vec::new();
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
            ended.extend(serde_json::from_str::<Vec<ExtensionId>>(line).unwrap_or_default());
            left.push(path);
        }
        self.add_ended_editor(ended.clone())?;
        for path in left {
            let _ = fs::remove_file(path);
        }
        let (path, file) = create_new_file(&folder, NOTE)?;
        let _ = file.try_lock();
        Ok(ExtensionStart { path, file, ended })
    }
}

impl ExtensionStart {
    #[cfg(test)]
    pub(crate) fn read_only(path: &std::path::Path) -> Self {
        Self {
            path: path.to_owned(),
            file: File::open(path).unwrap(),
            ended: Vec::new(),
        }
    }

    /// The extensions in the notes that were left over when this start began.
    pub fn ended(&self) -> &[ExtensionId] {
        &self.ended
    }

    /// Notes that one of `suspects` is to blame if the editor ends now.
    pub(crate) fn suspect(&mut self, suspects: &[ExtensionId]) -> io::Result<()> {
        let text = serde_json::to_string(suspects);
        let mut text = text.map_err(|error| io::Error::other(error.to_string()))?;
        text.push('\n');
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(text.as_bytes())?;
        self.file.set_len(text.len() as u64)?;
        self.file.sync_all()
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

/// Removes the note when the editor has run for some frames or ends by itself.
fn end_start(
    start: Option<ResMut<ExtensionStart>>,
    mut exits: MessageReader<AppExit>,
    mut frames: Local<u32>,
    mut commands: Commands,
) {
    let Some(start) = start else {
        return;
    };
    *frames += 1;
    if *frames >= FRAMES || exits.read().next().is_some() {
        let _ = fs::remove_file(&start.path);
        commands.remove_resource::<ExtensionStart>();
    }
}

pub(crate) fn add_systems(app: &mut App) {
    app.add_systems(Last, end_start);
}
