use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, Update};
use bevy_ecs::prelude::*;
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
        FeathersDialogFooter, FeathersDialogHeader,
    },
    display::{caption, label},
};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_input_focus::AutoFocus;
use bevy_inspector::{
    operation_tooltip::{described_tooltip, TooltipParts},
    overlay::InspectorOverlay,
};
use bevy_scene::prelude::*;
use bevy_ui::{px, widget::Text, Display, Node};
use bevy_ui_widgets::{popover::PopoverSide, Activate, ModalDialog, RequestClose};

use super::{
    discard_recovery_copy, files::seconds_now, find_copies, is_unattended, recovery_copies,
    restore_recovery_copy, set_problem, Recovery, RecoveryBase, RecoveryCopy, RecoveryProblem,
};
use crate::{
    activate_document, open_editor_dialog, EditorDocument, EditorShellAppExt, EditorStatusItem,
};

/// The dialog that asks whether to restore the copy with this id.
#[derive(Component)]
pub(super) struct RecoveryDialog(pub String);

#[derive(Component, Clone, Default)]
pub(super) struct RecoveryStatus;

pub(super) fn add_status(app: &mut App) {
    app.add_editor_status_item("document.recovery", EditorStatusItem::right(-30, status))
        .add_systems(Update, show_status);
}

fn status() -> impl Scene {
    bsn! {
        @caption("")
        RecoveryStatus
        Node { display: Display::None }
        @described_tooltip(PopoverSide::Top, |_, world| {
            let problem = world.resource::<RecoveryProblem>().0.clone().unwrap_or_default();
            TooltipParts {
                label: Some(problem.message),
                description: Some(problem.details),
                ..Default::default()
            }
        })
    }
}

fn show_status(
    problem: Res<RecoveryProblem>,
    mut items: Query<(&mut Text, &mut Node), With<RecoveryStatus>>,
) {
    let (text, display) = match &problem.0 {
        Some(problem) => (problem.message.as_str(), Display::Flex),
        None => ("", Display::None),
    };
    for (mut shown, mut node) in &mut items {
        if shown.0 != text {
            shown.0 = text.to_string();
        }
        if node.display != display {
            node.display = display;
        }
    }
}

/// Adds questions about the copies `ids`.
pub(super) fn ask_about(world: &mut World, ids: impl IntoIterator<Item = String>) {
    let mut dialogs = world.query::<&RecoveryDialog>();
    let open = dialogs.iter(world).map(|dialog| dialog.0.clone());
    let open = open.collect::<Vec<_>>();
    let mut recovery = world.resource_mut::<Recovery>();
    for id in ids {
        if !recovery.questions.contains(&id) && !open.contains(&id) {
            recovery.questions.push_back(id);
        }
    }
}

/// Asks about the copies of documents that cannot be opened from where they were saved.
pub(super) fn offer_new_documents(world: &mut World) {
    let copies = recovery_copies(world).into_iter();
    let copies = copies
        .filter(|copy| matches!(copy.base, RecoveryBase::Unsaved | RecoveryBase::Missing))
        .map(|copy| copy.id);
    ask_about(world, copies);
}

/// Asks about the copies of the documents that were opened.
pub(super) fn check_opened(world: &mut World) {
    let opened = core::mem::take(&mut world.resource_mut::<Recovery>().opened);
    let opened = opened
        .into_iter()
        .filter_map(|document| world.get::<EditorDocument>(document))
        .filter(|open| !open.location.is_empty())
        .filter_map(|open| Some((open.recovery?, open.location.clone())))
        .collect::<Vec<_>>();
    if opened.is_empty() {
        return;
    }
    let copies = recovery_copies(world).into_iter().filter(|copy| {
        opened
            .iter()
            .any(|(kind, location)| copy.kind == *kind && copy.location == *location)
    });
    ask_about(world, copies.map(|copy| copy.id));
}

/// Opens the dialog for the next question, once no other dialog is open.
pub(super) fn ask_next(world: &mut World) {
    if world.resource::<Recovery>().questions.is_empty() || is_unattended(world) {
        return;
    }
    let gizmo = world.get_resource::<TransformGizmoState>();
    let is_dragging = gizmo.is_some_and(|gizmo| gizmo.active);
    let mut dialogs = world.query_filtered::<(), With<ModalDialog>>();
    let mut overlays = world.query_filtered::<(), With<InspectorOverlay>>();
    if is_dragging || dialogs.iter(world).next().is_some() || overlays.iter(world).next().is_none()
    {
        return;
    }
    let copies = find_copies(world);
    while let Some(id) = world.resource_mut::<Recovery>().questions.pop_front() {
        let Some(found) = copies.iter().find(|found| found.copy.id == id) else {
            continue;
        };
        let mut documents = world.query::<(Entity, &EditorDocument)>();
        let document = documents.iter(world).find(|(_, open)| {
            open.recovery == Some(&*found.copy.kind) && open.location == found.copy.location
        });
        if let Some((document, _)) = document
            && !found.copy.location.is_empty()
        {
            activate_document(world, document);
        }
        if let Some(dialog) = open_editor_dialog(world, recovery_dialog(&found.copy)) {
            world.entity_mut(dialog).insert(RecoveryDialog(id));
        }
        return;
    }
}

/// Closes the dialog that asks about the copy `id`.
pub(super) fn close_question(world: &mut World, id: &str) {
    let mut dialogs = world.query::<(Entity, &RecoveryDialog)>();
    let dialogs = dialogs.iter(world).filter(|(_, dialog)| dialog.0 == id);
    for dialog in dialogs.map(|(entity, _)| entity).collect::<Vec<_>>() {
        world.despawn(dialog);
    }
}

fn answer(world: &mut World, restore: bool) {
    let mut dialogs = world.query::<(Entity, &RecoveryDialog)>();
    let dialog = dialogs.iter(world).next();
    let Some((dialog, id)) = dialog.map(|(entity, dialog)| (entity, dialog.0.clone())) else {
        return;
    };
    world.despawn(dialog);
    if restore {
        if let Err(reason) = restore_recovery_copy(world, &id) {
            set_problem(world, "Unsaved changes cannot be restored", reason);
        }
    } else if let Err(reason) = discard_recovery_copy(world, &id) {
        set_problem(world, "Unsaved changes cannot be discarded", reason);
    }
}

/// How long ago `made` was, in words.
pub(super) fn age(made: u64, now: u64) -> String {
    let minutes = now.saturating_sub(made) / 60;
    let (count, unit) = match minutes {
        0 => return "less than a minute ago".to_string(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    let end = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{end} ago")
}

fn recovery_dialog(copy: &RecoveryCopy) -> impl Scene + use<> {
    let name = match copy.location.is_empty() {
        true => &copy.name,
        false => &copy.location,
    };
    let message = format!("The editor ended before the changes to {name} were saved.");
    let made = format!("It made a copy of them {}.", age(copy.made, seconds_now()));
    let base = match copy.base {
        RecoveryBase::Unsaved => "It was never saved to a file. Restore opens it in a new tab.",
        RecoveryBase::Unchanged => {
            "Restore opens them as unsaved changes. The file stays as it is."
        }
        RecoveryBase::Changed => {
            "The file was changed since. Restore shows the copy in its place, and Undo shows the \
             file again."
        }
        RecoveryBase::Missing => "The file does not exist any more. Restore opens a new tab.",
    };
    bsn! {
        @FeathersDialog {
            @width: px(480),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Restore unsaved changes?")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(6),
                }
                Children [
                    @label(message)
                    --
                    @label(made)
                    --
                    @label(base)
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Discard") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer(world, false));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Restore") },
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
