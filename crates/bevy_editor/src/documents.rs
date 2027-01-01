//! The open documents of the editor. See [`EditorDocumentsPlugin`].

mod leave;
mod operations;
mod recovery;
mod tabs;

#[cfg(test)]
mod tests;

pub use leave::{cancel_leaving, leave_all_documents, leave_documents, open_editor_dialog};
pub use operations::{CloseDocument, SaveAllDocuments, SaveDocument, ShowDocument};
pub use recovery::{
    discard_recovery_copy, document_saved, recovery_copies, restore_recovery_copy,
    DiscardRecoveryCopy, DocumentRecovery, ListRecoveryCopies, RecoveryAppExt, RecoveryBase,
    RecoveryContent, RecoveryCopy, RecoveryFolder, RecoveryProblem, RecoveryProblemText,
    RecoverySettings, RestoreRecoveryCopy, ToggleRecoveryCopies,
};
pub(crate) use tabs::scroll_strip;
pub use tabs::{DocumentTab, EditorDocumentTabs};

pub(crate) use leave::{leave_or_discard, save_documents, DISCARD};
pub(crate) use tabs::document_tabs;

use alloc::{string::String, vec::Vec};

use bevy_app::{App, Plugin, PostUpdate, Update};
use bevy_ecs::{prelude::*, schedule::common_conditions::any_with_component};
use bevy_ui::UiSystems;

/// Shows a tab for each [`EditorDocument`] in the title bar, and adds the operations that save and
/// close documents to the File menu.
///
/// To open a document, spawn an entity with an [`EditorDocument`] and call [`activate_document`]. To
/// close it without a question, despawn it. An observer of [`DocumentActivated`] shows what belongs to
/// the active document and hides what belongs to the last one.
///
/// [`EditorScenePlugin`](crate::EditorScenePlugin) adds this plugin.
#[derive(Default)]
pub struct EditorDocumentsPlugin;

impl Plugin for EditorDocumentsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorDocuments>()
            .add_observer(add_document)
            .add_observer(remove_document)
            .add_systems(Update, leave::resume_saving)
            .add_systems(
                PostUpdate,
                (
                    tabs::sync_tabs.before(UiSystems::Prepare),
                    tabs::show_selected_tab.after(UiSystems::Layout),
                )
                    .run_if(any_with_component::<EditorDocumentTabs>),
            );
        operations::add_document_operations(app);
        recovery::add_recovery(app);
    }
}

/// A document that is open in the editor, such as a scene. See [`EditorDocumentsPlugin`].
///
/// One [without a tab](Self::without_tab) is shown elsewhere, such as a material in its own panel. It is
/// saved together with the active document, and the user is asked about it when the editor is closed.
#[derive(Component, Clone, Debug)]
pub struct EditorDocument {
    /// The name in the tab.
    pub name: String,
    /// Where the document is kept, such as the path of its file, or an empty text. The tab shows it in
    /// place of the name while another document has the same name.
    pub location: String,
    /// The path of the SVG document with the icon in the tab, if it has one.
    pub icon: Option<String>,
    /// A remark in the tab, such as that the file was changed by another program.
    pub note: String,
    is_unsaved: fn(&World, Entity) -> bool,
    save: fn(&mut World, Entity) -> DocumentSave,
    recovery: Option<&'static str>,
    has_tab: bool,
}

/// What happened when a document was asked to save itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentSave {
    /// It is saved.
    Saved,
    /// It has a question first, in the dialog with this entity. If the document is still unsaved when
    /// the dialog is gone, saving was canceled.
    Asking(Entity),
    /// It could not be saved, and has told the user why.
    Failed,
}

impl EditorDocument {
    /// A document that never has unsaved changes.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            location: String::new(),
            icon: None,
            note: String::new(),
            is_unsaved: |_, _| false,
            save: |_, _| DocumentSave::Saved,
            recovery: None,
            has_tab: true,
        }
    }

    /// Opens the document without a tab, so that it is never the active one.
    pub fn without_tab(mut self) -> Self {
        self.has_tab = false;
        self
    }

    /// Whether the document has a tab.
    pub fn has_tab(&self) -> bool {
        self.has_tab
    }

    /// Sets where the document is kept.
    pub fn with_location(mut self, location: impl Into<String>) -> Self {
        self.location = location.into();
        self
    }

    /// Sets the icon in the tab, as the path of an SVG document such as one of
    /// [`icons`](bevy_inspector::icons).
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Sets how to find out whether the document has unsaved changes, and how to save it.
    pub fn with_save(
        mut self,
        is_unsaved: fn(&World, Entity) -> bool,
        save: fn(&mut World, Entity) -> DocumentSave,
    ) -> Self {
        self.is_unsaved = is_unsaved;
        self.save = save;
        self
    }

    /// Keeps a copy of the unsaved changes that survives a crash, in the way that
    /// [`add_document_recovery`](RecoveryAppExt::add_document_recovery) has set for `kind`.
    pub fn with_recovery(mut self, kind: &'static str) -> Self {
        self.recovery = Some(kind);
        self
    }
}

/// The entities with an [`EditorDocument`], in the order they were opened, and which of them is active.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorDocuments {
    open: Vec<Entity>,
    active: Option<Entity>,
}

impl EditorDocuments {
    /// The document whose tab is selected.
    pub fn active(&self) -> Option<Entity> {
        self.active
    }

    /// The open documents, in the order of their tabs, together with those that have none.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = Entity> {
        self.open.iter().copied()
    }
}

/// Triggered when another document becomes the active one.
#[derive(Event, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentActivated {
    /// The document that was active before. It no longer exists if it was closed.
    pub old: Option<Entity>,
    /// The active document, or `None` when the last one was closed.
    pub new: Option<Entity>,
}

/// Selects the tab of `document`. Returns `false` if that is not an open document with a tab.
pub fn activate_document(world: &mut World, document: Entity) -> bool {
    if !has_tab(world, document) {
        return false;
    }
    let Some(mut documents) = world.get_resource_mut::<EditorDocuments>() else {
        return false;
    };
    if !documents.open.contains(&document) {
        return false;
    }
    if documents.active != Some(document) {
        let old = documents.active.replace(document);
        world.trigger(DocumentActivated {
            old,
            new: Some(document),
        });
        world.flush();
    }
    true
}

fn has_tab(world: &World, document: Entity) -> bool {
    world
        .get::<EditorDocument>(document)
        .is_some_and(EditorDocument::has_tab)
}

/// The documents without a tab that have unsaved changes.
fn unsaved_without_tab(world: &World) -> Vec<Entity> {
    let Some(documents) = world.get_resource::<EditorDocuments>() else {
        return Vec::new();
    };
    let without_tab = documents.iter().filter(|open| !has_tab(world, *open));
    without_tab
        .filter(|open| is_document_unsaved(world, *open))
        .collect()
}

/// Whether `document` has changes that would be lost if it were closed.
pub fn is_document_unsaved(world: &World, document: Entity) -> bool {
    world
        .get::<EditorDocument>(document)
        .is_some_and(|open| (open.is_unsaved)(world, document))
}

fn add_document(add: On<Add<EditorDocument>>, mut documents: ResMut<EditorDocuments>) {
    documents.open.push(add.entity);
}

fn remove_document(
    remove: On<Remove<EditorDocument>>,
    tabs: Query<&EditorDocument>,
    mut documents: ResMut<EditorDocuments>,
    mut commands: Commands,
) {
    let removed = remove.entity;
    let Some(index) = documents.open.iter().position(|open| *open == removed) else {
        return;
    };
    documents.open.remove(index);
    if documents.active == Some(removed) {
        let (before, after) = documents.open.split_at(index);
        let mut next = after.iter().chain(before.iter().rev()).copied();
        let next = next.find(|open| tabs.get(*open).is_ok_and(EditorDocument::has_tab));
        documents.active = next;
        commands.trigger(DocumentActivated {
            old: Some(removed),
            new: next,
        });
    }
}
