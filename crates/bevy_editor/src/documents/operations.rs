use alloc::{string::ToString, vec::Vec};

use bevy_app::App;
use bevy_ecs::prelude::*;
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    prelude::*,
};

use super::{
    activate_document, is_document_unsaved,
    leave::{is_asking, leave_or_discard, save_documents, DISCARD},
    unsaved_without_tab, EditorDocuments,
};
use crate::{cancel_with, write_handle_drag, EditorMenuEntry, EditorMenus, EditorPlugin};

const NO_DOCUMENT: &str = "Nothing is open";
const NO_TAB: &str = "The document has no tab";
const NOT_OPEN: &str = "The document is not open";

pub(super) fn add_document_operations(app: &mut App) {
    app.register_operation::<SaveDocument>()
        .register_operation::<SaveAllDocuments>()
        .register_operation::<ShowDocument>()
        .register_operation::<CloseDocument>();
    for binding in [
        KeyBinding::of::<SaveDocument>(KeyChord::character('s').with_ctrl()),
        KeyBinding::of::<SaveAllDocuments>(KeyChord::character('s').with_ctrl().with_alt()),
        KeyBinding::of::<CloseDocument>(KeyChord::character('w').with_ctrl()),
    ] {
        app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
    }
    let mut menus = app.world_mut().get_resource_or_init::<EditorMenus>();
    menus
        .menu_mut(EditorMenus::FILE)
        .insert(0, EditorMenuEntry::operation::<SaveDocument>())
        .insert(1, EditorMenuEntry::operation::<SaveAllDocuments>())
        .insert(2, EditorMenuEntry::Separator)
        .insert(3, EditorMenuEntry::operation::<CloseDocument>())
        .insert(4, EditorMenuEntry::Separator);
}

fn with_unsaved_or_document() -> AvailabilitySystem {
    AvailabilitySystem::new(|_: InRef<OperationArgs>, world: &World| {
        world.resource::<EditorDocuments>().active().is_some()
            || !unsaved_without_tab(world).is_empty()
    })
}

fn with_document() -> AvailabilitySystem {
    AvailabilitySystem::new(|_: InRef<OperationArgs>, documents: Res<EditorDocuments>| {
        documents.active().is_some()
    })
}

fn no_document() -> ReasonSystem {
    ReasonSystem::new(|_: InRef<OperationArgs>| Some(NO_DOCUMENT.to_string()))
}

fn saved_or_not(is_saved: bool) -> OperationOutcome {
    match is_saved {
        true => OperationOutcome::Finished,
        false => OperationOutcome::Canceled,
    }
}

/// The open document in the argument `document`, or the active one without it.
fn document_in(world: &World, args: &OperationArgs) -> Option<Entity> {
    let documents = world.resource::<EditorDocuments>();
    let document = args.get::<Entity>("document").copied();
    document
        .or(documents.active())
        .filter(|document| documents.iter().any(|open| open == *document))
}

/// Selects the tab of the document in the argument `document`.
pub struct ShowDocument;

impl ShowDocument {
    /// The arguments that show `document`.
    pub fn args(document: Entity) -> OperationArgs {
        OperationArgs::new().with("document", document)
    }
}

impl Operation for ShowDocument {
    const ID: &'static str = "document.show";
    const LABEL: &'static str = "Show Document";
    const DESCRIPTION: &'static str = "Selects the tab of a document";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new::<Entity>("document", "The document")];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            match document_in(world, args) {
                Some(document) if activate_document(world, document) => OperationOutcome::Finished,
                Some(_) => cancel_with(world, NO_TAB),
                None => cancel_with(world, NOT_OPEN),
            }
        })
    }
}

/// Saves the active document and those without a tab.
pub struct SaveDocument;

impl Operation for SaveDocument {
    const ID: &'static str = "document.save";
    const LABEL: &'static str = "Save";
    const DESCRIPTION: &'static str =
        "Saves what is open in the selected tab, and the files without a tab that were changed";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            if is_asking(world) {
                return OperationOutcome::Canceled;
            }
            let active = world.resource::<EditorDocuments>().active();
            let mut documents = unsaved_without_tab(world);
            documents.extend(active);
            let is_saved = save_documents(world, documents, |_| {});
            saved_or_not(is_saved)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_unsaved_or_document())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_document())
    }
}

/// Saves every document with unsaved changes.
pub struct SaveAllDocuments;

impl Operation for SaveAllDocuments {
    const ID: &'static str = "document.save_all";
    const LABEL: &'static str = "Save All";
    const DESCRIPTION: &'static str = "Saves every document with unsaved changes";

    fn system() -> OperationSystem {
        OperationSystem::new(|_: InRef<OperationArgs>, world: &mut World| {
            if is_asking(world) {
                return OperationOutcome::Canceled;
            }
            write_handle_drag(world);
            let open = world.resource::<EditorDocuments>().iter();
            let unsaved = open.filter(|document| is_document_unsaved(world, *document));
            let unsaved = unsaved.collect();
            let is_saved = save_documents(world, unsaved, |_| {});
            saved_or_not(is_saved)
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_unsaved_or_document())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_document())
    }
}

/// Closes the document in the argument `document`, or the active one without it. If it has unsaved
/// changes, the user is asked first.
pub struct CloseDocument;

impl CloseDocument {
    /// The arguments that close `document`.
    pub fn args(document: Entity) -> OperationArgs {
        OperationArgs::new().with("document", document)
    }
}

impl Operation for CloseDocument {
    const ID: &'static str = "document.close";
    const LABEL: &'static str = "Close";
    const DESCRIPTION: &'static str = "Closes the selected tab";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new::<Entity>("document", "The document. The active one if it is left out")
            .optional(),
        DISCARD,
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(document) = document_in(world, args) else {
                return cancel_with(world, NOT_OPEN);
            };
            leave_or_discard(world, args, Vec::from([document]), move |world| {
                world.despawn(document);
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_document())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_document())
    }
}
