use alloc::{boxed::Box, collections::VecDeque, format, string::String, vec::Vec};

use bevy_camera::visibility::Visibility;
use bevy_ecs::prelude::*;
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
        FeathersDialogFooter, FeathersDialogHeader,
    },
    display::{caption, label},
};
use bevy_input_focus::AutoFocus;
use bevy_inspector::overlay::InspectorOverlay;
use bevy_log::warn;
use bevy_operations::prelude::*;
use bevy_scene::prelude::*;
use bevy_ui::{px, Node};
use bevy_ui_widgets::{Activate, RequestClose};

use super::{
    activate_document, is_document_unsaved,
    recovery::{discard_changes, document_saved},
    tabs::tab_name,
    DocumentSave, EditorDocument, EditorDocuments,
};
use crate::{cancel_with, is_unattended, write_handle_drag, Unattended};

type Then = Box<dyn FnOnce(&mut World) + Send + Sync>;

/// What happens after the question about unsaved changes, on its dialog.
#[derive(Component)]
pub(super) struct LeaveDialog {
    unsaved: Vec<Entity>,
    then: Then,
}

/// Documents that are being saved one after the other.
#[derive(Resource)]
pub(super) struct Saving {
    documents: Vec<Entity>,
    left: VecDeque<Entity>,
    /// The document that asks something, and its dialog.
    asking: Option<(Entity, Entity)>,
    then: Then,
}

/// Runs `then` once no changes of `documents` can be lost by it.
///
/// If some of them are unsaved, a dialog asks whether to save them. `then` runs after they are saved,
/// or at once if the user does not want them saved. It never runs if the user cancels or a document
/// cannot be saved. A later call takes the place of a question that is still open.
pub fn leave_documents(
    world: &mut World,
    documents: impl IntoIterator<Item = Entity>,
    then: impl FnOnce(&mut World) + Send + Sync + 'static,
) {
    cancel_leaving(world);
    write_handle_drag(world);
    let mut unsaved = documents.into_iter().collect::<Vec<_>>();
    unsaved.retain(|document| is_document_unsaved(world, *document));
    if unsaved.is_empty() {
        then(world);
        return;
    }
    if let [document] = unsaved[..] {
        activate_document(world, document);
    }
    let names = unsaved.iter().map(|document| tab_name(world, *document));
    let dialog = leave_dialog(names.collect());
    if let Some(dialog) = open_editor_dialog(world, dialog) {
        let then = Box::new(then);
        world
            .entity_mut(dialog)
            .insert(LeaveDialog { unsaved, then });
    } else {
        warn!("There are unsaved changes and no window to ask about them in");
    }
}

/// Runs `then` once no changes of any open document can be lost by it. See [`leave_documents`].
pub fn leave_all_documents(
    world: &mut World,
    then: impl FnOnce(&mut World) + Send + Sync + 'static,
) {
    let documents = world.get_resource::<EditorDocuments>();
    let documents = documents.map(|documents| documents.open.clone());
    leave_documents(world, documents.unwrap_or_default(), then);
}

/// Spawns `dialog` on top of the editor and returns its entity. The editor is shown if it was hidden.
/// Returns `None` if there is no editor, the dialog cannot be spawned or the app is [`Unattended`].
pub fn open_editor_dialog(world: &mut World, dialog: impl Scene) -> Option<Entity> {
    if let Some(mut unattended) = world.get_resource_mut::<Unattended>() {
        unattended.asked = true;
        return None;
    }
    let mut overlays = world.query_filtered::<Entity, With<InspectorOverlay>>();
    let overlay = overlays.iter(world).next()?;
    if let Some(mut visibility) = world.get_mut::<Visibility>(overlay)
        && *visibility == Visibility::Hidden
    {
        *visibility = Visibility::Inherited;
    }
    match world.spawn_scene(dialog) {
        Ok(mut dialog) => Some(dialog.insert(ChildOf(overlay)).id()),
        Err(error) => {
            warn!("A dialog cannot be shown: {error}");
            None
        }
    }
}

/// Whether a question about unsaved changes or of a document that is being saved is open.
pub(super) fn is_asking(world: &mut World) -> bool {
    let mut dialogs = world.query_filtered::<(), With<LeaveDialog>>();
    dialogs.iter(world).next().is_some() || world.contains_resource::<Saving>()
}

/// Gives up what [`leave_documents`] and the save operations wait for, and closes their dialogs. What
/// was to happen after saving does not happen.
pub fn cancel_leaving(world: &mut World) {
    let mut dialogs = world.query_filtered::<Entity, With<LeaveDialog>>();
    let mut dialogs = dialogs.iter(world).collect::<Vec<_>>();
    if let Some(saving) = world.remove_resource::<Saving>() {
        dialogs.extend(saving.asking.map(|(_, dialog)| dialog));
    }
    for dialog in dialogs {
        if let Ok(dialog) = world.get_entity_mut(dialog) {
            dialog.despawn();
        }
    }
}

/// The parameter for operations that close documents, see [`leave_or_discard`].
pub(crate) const DISCARD: OperationParam = OperationParam::with_default::<bool>(
    "discard",
    "Whether unsaved changes are thrown away without a question",
    &|| false,
);

/// Runs `then` like [`leave_documents`], or at once if the argument of [`DISCARD`] says so.
pub(crate) fn leave_or_discard(
    world: &mut World,
    args: &OperationArgs,
    mut documents: Vec<Entity>,
    then: impl FnOnce(&mut World) + Send + Sync + 'static,
) -> OperationOutcome {
    if *args.required::<bool>("discard") {
        cancel_leaving(world);
        write_handle_drag(world);
        discard_changes(world, &documents);
        then(world);
        return OperationOutcome::Finished;
    }
    if is_unattended(world) {
        write_handle_drag(world);
        documents.retain(|document| is_document_unsaved(world, *document));
        if !documents.is_empty() {
            let names = documents.iter().map(|document| tab_name(world, *document));
            let names = names.collect::<Vec<_>>().join(", ");
            let problem = format!(
                "There are unsaved changes in {names}. Save them first, or set `discard` to throw \
                 them away"
            );
            return cancel_with(world, problem);
        }
    }
    leave_documents(world, documents, then);
    OperationOutcome::Finished
}

/// Saves `documents` one after the other, and runs `then` if all of them are saved afterwards. Returns
/// `false` if one could not be saved.
pub(crate) fn save_documents(
    world: &mut World,
    documents: Vec<Entity>,
    then: impl FnOnce(&mut World) + Send + Sync + 'static,
) -> bool {
    cancel_leaving(world);
    write_handle_drag(world);
    world.insert_resource(Saving {
        left: documents.iter().copied().collect(),
        documents,
        asking: None,
        then: Box::new(then),
    });
    continue_saving(world)
}

fn continue_saving(world: &mut World) -> bool {
    let Some(mut saving) = world.remove_resource::<Saving>() else {
        return true;
    };
    let mut is_saved = true;
    while let Some(document) = saving.left.pop_front() {
        let Some(open) = world.get::<EditorDocument>(document) else {
            continue;
        };
        match (open.save)(world, document) {
            DocumentSave::Saved => document_saved(world, document),
            DocumentSave::Failed => is_saved = false,
            DocumentSave::Asking(dialog) => {
                activate_document(world, document);
                saving.asking = Some((document, dialog));
                world.insert_resource(saving);
                return true;
            }
        }
    }
    let unsaved = saving
        .documents
        .iter()
        .find(|document| is_document_unsaved(world, **document));
    match unsaved {
        Some(document) => {
            activate_document(world, *document);
            false
        }
        None => {
            (saving.then)(world);
            is_saved
        }
    }
}

/// Goes on with saving once the question of a document was answered.
pub(super) fn resume_saving(
    saving: Option<ResMut<Saving>>,
    dialogs: Query<()>,
    mut commands: Commands,
) {
    let Some(mut saving) = saving else {
        return;
    };
    let Some((document, dialog)) = saving.asking else {
        return;
    };
    if dialogs.contains(dialog) {
        return;
    }
    saving.asking = None;
    commands.queue(move |world: &mut World| {
        if is_document_unsaved(world, document) {
            world.remove_resource::<Saving>();
        } else {
            continue_saving(world);
        }
    });
}

fn answer(world: &mut World, save: bool) {
    let mut dialogs = world.query_filtered::<Entity, With<LeaveDialog>>();
    let Some(dialog) = dialogs.iter(world).next() else {
        return;
    };
    let mut dialog = world.entity_mut(dialog);
    let question = dialog.take::<LeaveDialog>();
    dialog.despawn();
    let Some(LeaveDialog { unsaved, then }) = question else {
        return;
    };
    match save {
        true => {
            save_documents(world, unsaved, then);
        }
        false => {
            discard_changes(world, &unsaved);
            then(world);
        }
    }
}

fn leave_dialog(names: Vec<String>) -> impl Scene {
    let question = match &names[..] {
        [name] => format!("Save the changes to {name}?"),
        names => format!("Save the changes to these {} documents?", names.len()),
    };
    let names = if names.len() > 1 { names } else { Vec::new() };
    let rows = names.into_iter().map(label).collect::<Vec<_>>();
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Unsaved changes")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(question)
                    --
                    {rows}
                    --
                    @label("They are lost if they are not saved.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Cancel") },
                    }
                    on(|activate: On<Activate>, mut commands: Commands| {
                        commands.trigger(RequestClose { source: activate.event_target() });
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Don't Save") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer(world, false));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Save") },
                        @variant: ButtonVariant::Primary,
                    }
                    AutoFocus
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer(world, true));
                    })
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}
