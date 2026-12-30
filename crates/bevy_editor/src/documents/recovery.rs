mod files;
mod operations;
mod question;

#[cfg(test)]
mod tests;

pub use operations::{
    DiscardRecoveryCopy, ListRecoveryCopies, RestoreRecoveryCopy, ToggleRecoveryCopies,
};

use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{cmp::Reverse, time::Duration};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use bevy_app::{App, AppExit, Last, PostStartup, PostUpdate, Update};
use bevy_ecs::{
    entity::EntityHashMap,
    message::{MessageCursor, Messages},
    prelude::*,
    reflect::ReflectResource,
};
use bevy_log::{error, warn};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
#[cfg(feature = "bevy_settings")]
use bevy_settings::{ReflectSettingsGroup, SettingsGroup};
use bevy_tasks::{block_on, futures::check_ready, IoTaskPool, Task};

use super::{activate_document, is_document_unsaved, EditorDocument};
use crate::is_unattended;
use files::{hash, write_copy, Header, RunFolder, StoredCopy};

/// The pause in editing after which a copy is written.
const PAUSE: Duration = Duration::from_secs(3);

/// The folder for copies of documents with unsaved changes. Without this resource there are none.
///
/// Each run of the editor has its own folder in it, so several editors can share it. Documents take
/// part with [`EditorDocument::with_recovery`].
#[derive(Resource, Clone, Debug)]
pub struct RecoveryFolder(pub PathBuf);

impl RecoveryFolder {
    /// A folder in `parent` for the project in the folder `project` alone.
    pub fn of_project(parent: &Path, project: &Path) -> Self {
        let name = project.file_name().unwrap_or_default().to_string_lossy();
        let id = hash(project.as_os_str().as_encoded_bytes());
        Self(parent.join(format!("{name}-{id:016x}")))
    }
}

/// Whether and how often copies of unsaved changes are written. It is saved between runs with the
/// `bevy_settings` feature and `SettingsPlugin`.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
#[reflect(Resource, Default, Clone, Debug, PartialEq)]
#[cfg_attr(feature = "bevy_settings", derive(SettingsGroup))]
#[cfg_attr(feature = "bevy_settings", reflect(SettingsGroup))]
#[cfg_attr(
    feature = "bevy_settings",
    settings_group(group = "recovery", file = "editor")
)]
pub struct RecoverySettings {
    /// Whether copies are written.
    pub enabled: bool,
    /// The most seconds between a change and the copy that has it. A pause in editing writes one sooner.
    pub interval: u32,
}

impl Default for RecoverySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: 60,
        }
    }
}

/// Why copies cannot be written or restored, for the status bar.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryProblem(pub Option<RecoveryProblemText>);

/// A problem in one line, and more about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryProblemText {
    /// What is wrong.
    pub message: String,
    /// Why.
    pub details: String,
}

/// How a kind of document is copied and restored. See [`RecoveryAppExt::add_document_recovery`].
#[derive(Clone, Copy, Debug)]
pub struct DocumentRecovery {
    /// A number that is another one after each change of a document.
    pub version: fn(&World, Entity) -> u64,
    /// What to write into the copy of a document.
    pub content: fn(&World, Entity) -> RecoveryContent,
    /// What is saved at an [`EditorDocument::location`] now, or `None` if nothing is.
    pub saved: fn(&World, &str) -> Option<Vec<u8>>,
    /// Opens the text of a copy as unsaved changes and returns the document. If nothing is saved at the
    /// copy's location, that is a new document.
    pub restore: fn(&mut World, &RecoveryCopy, &str) -> Result<Entity, String>,
}

/// The content of a copy that is about to be written.
pub struct RecoveryContent {
    /// What the document was opened from or saved as last, or `None` if it was never saved.
    pub saved: Option<Vec<u8>>,
    /// Makes the text of the copy. It runs on another thread.
    pub text: Box<dyn FnOnce() -> Result<String, String> + Send>,
}

/// A copy of unsaved changes that is left from an editor that did not end normally.
#[derive(Reflect, Clone, Debug, PartialEq, Eq)]
pub struct RecoveryCopy {
    /// Names the copy for [`restore_recovery_copy`] and [`discard_recovery_copy`].
    pub id: String,
    /// The kind of document.
    pub kind: String,
    /// The name the document had.
    pub name: String,
    /// The [`EditorDocument::location`], or an empty text if the document was never saved.
    pub location: String,
    /// When it was made, in seconds since 1970.
    pub made: u64,
    /// What happened to the saved document since.
    pub base: RecoveryBase,
}

/// What happened to a saved document since a [`RecoveryCopy`] of it was made.
#[derive(Reflect, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryBase {
    /// It was never saved.
    Unsaved,
    /// Nothing.
    Unchanged,
    /// Its content is another one.
    Changed,
    /// It does not exist any more.
    Missing,
}

/// Adds kinds of documents that have recovery copies.
pub trait RecoveryAppExt {
    /// Sets how documents with [`EditorDocument::with_recovery`] of the same `kind` are copied.
    fn add_document_recovery(
        &mut self,
        kind: &'static str,
        recovery: DocumentRecovery,
    ) -> &mut Self;
}

impl RecoveryAppExt for App {
    fn add_document_recovery(
        &mut self,
        kind: &'static str,
        recovery: DocumentRecovery,
    ) -> &mut Self {
        let mut state = self.world_mut().get_resource_or_init::<Recovery>();
        state.kinds.insert(kind, recovery);
        self
    }
}

/// The copies of this run, and those that others left.
#[derive(Resource, Default)]
struct Recovery {
    kinds: BTreeMap<&'static str, DocumentRecovery>,
    run: Option<RunFolder>,
    written: u32,
    documents: EntityHashMap<OpenDocument>,
    /// The folders of runs that did not end normally. They stay locked, so that only one editor offers
    /// their copies.
    ended: Vec<RunFolder>,
    /// How many copies [`recovery_copies`] found last.
    left: usize,
    /// The documents that were opened since the last update.
    opened: Vec<Entity>,
    /// The ids of the copies to ask about.
    questions: VecDeque<String>,
}

/// The copy of a document that is open.
struct OpenDocument {
    kind: &'static str,
    version: u64,
    changed: Instant,
    /// Since when it has changes that no copy has.
    waiting: Option<Instant>,
    not_before: Option<Instant>,
    file: Option<PathBuf>,
    writing: Option<Task<Result<(), String>>>,
    /// The copies it was restored from. They stay until it is saved or its changes are discarded.
    restored: Vec<PathBuf>,
    /// The version that is the same as the last of those copies.
    restored_version: Option<u64>,
    /// Whether the user did not want its changes saved.
    is_discarded: bool,
}

impl OpenDocument {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            version: 0,
            changed: Instant::now(),
            waiting: None,
            not_before: None,
            file: None,
            writing: None,
            restored: Vec::new(),
            restored_version: None,
            is_discarded: false,
        }
    }

    fn is_due(&self, now: Instant, interval: Duration) -> bool {
        let is_over = |since: Instant, wait: Duration| now.duration_since(since) >= wait;
        self.writing.is_none()
            && self.not_before.is_none_or(|time| now >= time)
            && self.waiting.is_some_and(|waiting| {
                is_over(self.changed, PAUSE.min(interval)) || is_over(waiting, interval)
            })
    }

    /// Whether a file has its changes, or those from a moment ago.
    fn has_copy(&self) -> bool {
        self.file.is_some() || self.restored_version == Some(self.version)
    }

    /// Notes that `file` was opened as the changes of the document, which now has `version`.
    fn restored_from(&mut self, file: PathBuf, version: u64) {
        self.restored.push(file);
        if self.file.is_none() {
            self.version = version;
            self.restored_version = Some(version);
            self.waiting = None;
        }
    }

    /// Removes its own copy.
    fn remove_file(&mut self) {
        if let Some(writing) = self.writing.take() {
            let _ = block_on(writing);
        }
        if let Some(file) = self.file.take() {
            remove(&file);
        }
    }

    /// Removes its own copy and those it was restored from.
    fn remove_all(&mut self) {
        self.remove_file();
        self.restored_version = None;
        for file in self.restored.drain(..) {
            remove(&file);
        }
    }

    /// Notes how writing ended. Returns the reason if it failed.
    fn finish(&mut self, result: Result<(), String>, retry: Instant) -> Option<String> {
        self.writing = None;
        match result {
            Ok(()) => {
                self.not_before = None;
                None
            }
            Err(reason) => {
                self.waiting.get_or_insert_with(Instant::now);
                self.not_before = Some(retry);
                Some(reason)
            }
        }
    }
}

fn remove(file: &PathBuf) {
    if let Err(error) = fs::remove_file(file)
        && file.exists()
    {
        warn!("{} cannot be removed: {error}", file.display());
    }
}

pub(super) fn add_recovery(app: &mut App) {
    app.init_resource::<Recovery>()
        .init_resource::<RecoverySettings>()
        .init_resource::<RecoveryProblem>()
        .register_type::<RecoverySettings>()
        .register_type::<RecoveryCopy>()
        .add_observer(add_document)
        .add_observer(remove_document)
        .add_systems(
            PostStartup,
            question::offer_new_documents.run_if(resource_exists::<RecoveryFolder>),
        )
        .add_systems(
            Update,
            (question::check_opened, question::ask_next)
                .chain()
                .run_if(resource_exists::<RecoveryFolder>),
        )
        .add_systems(
            PostUpdate,
            update_copies.run_if(resource_exists::<RecoveryFolder>),
        )
        .add_systems(
            Last,
            finish_copies.run_if(resource_exists::<RecoveryFolder>),
        );
    #[cfg(feature = "bevy_settings")]
    crate::viewport::save_on_change::<RecoverySettings>(app);
    operations::add_recovery_operations(app);
    question::add_status(app);
}

fn add_document(
    add: On<Add<EditorDocument>>,
    documents: Query<&EditorDocument>,
    unattended: Option<Res<crate::Unattended>>,
    mut recovery: ResMut<Recovery>,
) {
    let kind = documents
        .get(add.entity)
        .ok()
        .and_then(|open| open.recovery);
    if let Some(kind) = kind {
        let document = OpenDocument::new(kind);
        recovery.documents.insert(add.entity, document);
        if unattended.is_none() {
            recovery.opened.push(add.entity);
        }
    }
}

fn remove_document(remove: On<Remove<EditorDocument>>, mut recovery: ResMut<Recovery>) {
    if let Some(mut document) = recovery.documents.remove(&remove.entity) {
        document.remove_file();
        if document.is_discarded {
            document.remove_all();
        }
        recovery.left += document.restored.len();
        recovery.remove_empty_runs();
    }
}

/// Notes that the user does not want the unsaved changes of `documents` saved.
pub(super) fn discard_changes(world: &mut World, documents: &[Entity]) {
    if !world.contains_resource::<Recovery>() {
        return;
    }
    world.resource_scope(|world, mut recovery: Mut<Recovery>| {
        let Recovery {
            kinds,
            documents: all,
            ..
        } = &mut *recovery;
        for document in documents {
            if let Some(open) = all.get_mut(document)
                && is_document_unsaved(world, *document)
            {
                open.is_discarded = true;
                if let Some(kind) = kinds.get(open.kind) {
                    open.version = (kind.version)(world, *document);
                }
            }
        }
    });
}

/// Removes the recovery copies of `document`, which was saved.
///
/// A document that is saved by its [`EditorDocument::with_save`] needs this only if that function returns
/// [`DocumentSave::Asking`](super::DocumentSave::Asking).
pub fn document_saved(world: &mut World, document: Entity) {
    if !world.contains_resource::<Recovery>() || is_document_unsaved(world, document) {
        return;
    }
    let mut recovery = world.resource_mut::<Recovery>();
    if let Some(open) = recovery.documents.get_mut(&document) {
        open.remove_all();
        recovery.remove_empty_runs();
    }
}

impl Recovery {
    fn remove_empty_runs(&mut self) {
        self.ended.retain_mut(|run| !run.remove_if_empty());
    }

    /// Starts to write a copy of `document`.
    fn write(&mut self, world: &World, document: Entity) -> Result<(), String> {
        let (Some(folder), Some(open), Some(tab)) = (
            world.get_resource::<RecoveryFolder>(),
            self.documents.get_mut(&document),
            world.get::<EditorDocument>(document),
        ) else {
            return Ok(());
        };
        let Some(kind) = self.kinds.get(open.kind) else {
            return Ok(());
        };
        if !self.run.as_ref().is_some_and(RunFolder::exists) {
            let run = RunFolder::create(&folder.0)
                .map_err(|error| format!("{}: {error}", folder.0.display()))?;
            self.run = Some(run);
        }
        let Some(run) = &self.run else {
            return Ok(());
        };
        let file = match &open.file {
            Some(file) if file.starts_with(&run.path) => file.clone(),
            _ => {
                self.written += 1;
                run.file(self.written)
            }
        };
        let header = Header {
            kind: open.kind,
            name: tab.name.clone(),
            location: tab.location.clone(),
        };
        let RecoveryContent { saved, text } = (kind.content)(world, document);
        open.file = Some(file.clone());
        open.waiting = None;
        open.writing = Some(IoTaskPool::get().spawn(async move {
            let text = text()?;
            write_copy(&file, &header, saved.as_deref(), &text)
                .map_err(|error| format!("{}: {error}", file.display()))
        }));
        Ok(())
    }
}

fn update_copies(world: &mut World) {
    let settings = world.resource::<RecoverySettings>().clone();
    let interval = Duration::from_secs(settings.interval.into());
    let now = Instant::now();
    let (problem, is_written) = world.resource_scope(|world, mut recovery: Mut<Recovery>| {
        let recovery = &mut *recovery;
        let mut problem = None;
        let mut is_written = false;
        let documents = recovery.documents.keys().copied().collect::<Vec<_>>();
        for document in documents {
            let Some(open) = recovery.documents.get_mut(&document) else {
                continue;
            };
            if let Some(writing) = &mut open.writing
                && let Some(result) = check_ready(writing)
            {
                is_written |= result.is_ok();
                problem = open.finish(result, now + interval).or(problem);
            }
            if let Some(kind) = recovery.kinds.get(open.kind) {
                let version = (kind.version)(world, document);
                if version != open.version {
                    open.version = version;
                    open.changed = now;
                    open.waiting.get_or_insert(now);
                    open.is_discarded = false;
                }
            }
            if !is_document_unsaved(world, document) {
                open.waiting = None;
                open.remove_file();
                continue;
            }
            if !settings.enabled {
                open.remove_file();
                continue;
            }
            if !open.has_copy() {
                open.waiting.get_or_insert(now);
            }
            if open.is_due(now, interval)
                && let Err(reason) = recovery.write(world, document)
                && let Some(open) = recovery.documents.get_mut(&document)
            {
                problem = open.finish(Err(reason), now + interval).or(problem);
            }
        }
        (problem, is_written)
    });
    if let Some(reason) = problem {
        set_problem(world, "Unsaved changes cannot be copied", reason);
    } else if is_written && world.resource::<RecoveryProblem>().0.is_some() {
        world.resource_mut::<RecoveryProblem>().0 = None;
    }
}

fn set_problem(world: &mut World, message: &str, details: String) {
    let problem = RecoveryProblemText {
        message: message.to_string(),
        details,
    };
    let mut shown = world.resource_mut::<RecoveryProblem>();
    if shown.0.as_ref() != Some(&problem) {
        error!("{message}: {}", problem.details);
        shown.0 = Some(problem);
    }
}

/// Removes the copies when the app ends. Unsaved changes that the user was not asked about keep theirs.
fn finish_copies(world: &mut World, mut exits: Local<MessageCursor<AppExit>>) {
    let messages = world.get_resource::<Messages<AppExit>>();
    if !messages.is_some_and(|messages| exits.read(messages).count() > 0) {
        return;
    }
    let is_enabled = world.resource::<RecoverySettings>().enabled;
    world.resource_scope(|world, mut recovery: Mut<Recovery>| {
        let documents = recovery.documents.keys().copied().collect::<Vec<_>>();
        for document in documents {
            let Some(open) = recovery.documents.get_mut(&document) else {
                continue;
            };
            if open.is_discarded {
                open.remove_all();
                continue;
            }
            if !is_document_unsaved(world, document) {
                open.remove_file();
                continue;
            }
            if let Some(writing) = open.writing.take() {
                open.finish(block_on(writing), Instant::now());
            }
            if !is_enabled || (open.waiting.is_none() && open.has_copy()) {
                continue;
            }
            let written = recovery.write(world, document);
            if let Some(open) = recovery.documents.get_mut(&document) {
                let written = match (written, open.writing.take()) {
                    (Ok(()), Some(writing)) => block_on(writing),
                    (written, _) => written,
                };
                if let Some(reason) = open.finish(written, Instant::now()) {
                    error!("Unsaved changes cannot be copied: {reason}");
                }
            }
        }
        recovery.remove_empty_runs();
        if let Some(run) = &mut recovery.run {
            run.remove_if_empty();
        }
    });
}

/// The copies that editors left which did not end normally, the latest first. Copies that are the same as
/// what is saved are removed.
pub fn recovery_copies(world: &mut World) -> Vec<RecoveryCopy> {
    let found = find_copies(world);
    found.into_iter().map(|found| found.copy).collect()
}

fn find_copies(world: &mut World) -> Vec<StoredCopy> {
    let Some(RecoveryFolder(folder)) = world.get_resource::<RecoveryFolder>().cloned() else {
        return Vec::new();
    };
    world.resource_scope(|world, mut recovery: Mut<Recovery>| {
        let known = recovery.run.iter().chain(&recovery.ended);
        let known = known.map(|run| run.path.as_path()).collect::<Vec<_>>();
        let ended = RunFolder::take_ended(&folder, &known);
        recovery.ended.extend(ended);

        let mut copies = Vec::new();
        for mut found in recovery.ended.iter().flat_map(RunFolder::copies) {
            let mut open = recovery.documents.values();
            let is_restored = open.any(|open| open.restored.contains(&found.file));
            let Some(kind) = recovery.kinds.get(&*found.copy.kind) else {
                continue;
            };
            if is_restored {
                continue;
            }
            let location = &found.copy.location;
            if !location.is_empty() {
                let saved = (kind.saved)(world, location);
                if saved.is_some()
                    && let Ok(text) = found.text()
                    && saved.as_deref() == Some(text.as_bytes())
                {
                    remove(&found.file);
                    continue;
                }
                found.copy.base = match saved.as_deref().map(hash) {
                    None => RecoveryBase::Missing,
                    saved if saved == found.saved => RecoveryBase::Unchanged,
                    Some(_) => RecoveryBase::Changed,
                };
            }
            copies.push(found);
        }
        recovery.remove_empty_runs();
        copies.sort_by_key(|found| Reverse(found.copy.made));
        recovery.left = copies.len();
        copies
    })
}

fn find_copy(world: &mut World, id: &str) -> Result<StoredCopy, String> {
    let mut copies = find_copies(world).into_iter();
    copies
        .find(|found| found.copy.id == id)
        .ok_or_else(|| format!("There is no recovery copy `{id}`"))
}

/// Opens the copy `id` as unsaved changes of its document, which is opened if it is not yet, and returns
/// the document. The copy goes away once the document is saved or its unsaved changes are discarded.
pub fn restore_recovery_copy(world: &mut World, id: &str) -> Result<Entity, String> {
    let found = find_copy(world, id)?;
    let text = found.text().map_err(|error| error.to_string())?;
    let kinds = &world.resource::<Recovery>().kinds;
    let Some(kind) = kinds.get(&*found.copy.kind).copied() else {
        return Err(format!("Nothing can open a `{}`", found.copy.kind));
    };
    let document = (kind.restore)(world, &found.copy, &text)?;
    world.flush();
    let version = (kind.version)(world, document);
    let mut recovery = world.resource_mut::<Recovery>();
    recovery.left -= 1;
    if let Some(open) = recovery.documents.get_mut(&document) {
        open.restored_from(found.file, version);
    }
    question::close_question(world, id);
    activate_document(world, document);
    Ok(document)
}

/// Removes the copy `id`.
pub fn discard_recovery_copy(world: &mut World, id: &str) -> Result<(), String> {
    let found = find_copy(world, id)?;
    fs::remove_file(&found.file).map_err(|error| error.to_string())?;
    let mut recovery = world.resource_mut::<Recovery>();
    recovery.left -= 1;
    recovery.remove_empty_runs();
    question::close_question(world, id);
    Ok(())
}
