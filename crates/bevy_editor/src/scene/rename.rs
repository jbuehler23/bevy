use alloc::{format, string::String, vec, vec::Vec};

use bevy_ecs::prelude::*;
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
        FeathersDialogFooter, FeathersDialogHeader, FeathersTextInput, FeathersTextInputContainer,
    },
    display::{caption, label},
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusCause, FocusedInput, InputFocus};
use bevy_operations::prelude::*;
use bevy_scene::prelude::*;
use bevy_text::{EditableText, TextEdit};
use bevy_ui::{px, widget::Text, Node};
use bevy_ui_widgets::{Activate, RequestClose};

use super::operations::RenameEntity;

const NOT_A_NAME: &str =
    "A name has only letters, digits and underscores, and does not start with a digit.";

/// Marker for the dialog that asks for the name of an entity.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct RenameDialog;

/// The text input of the dialog, with the name it starts with.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct RenameInput(String);

#[derive(Component, Clone, Debug, Default)]
pub(super) struct RenameProblem;

pub(super) fn open_rename_dialog(world: &mut World, overlay: Entity, entity: Entity, name: String) {
    let mut dialogs = world.query_filtered::<Entity, With<RenameDialog>>();
    if dialogs.iter(world).next().is_none() {
        world
            .commands()
            .entity(overlay)
            .queue_spawn_related_scenes::<Children>(vec![rename_dialog(entity, name)]);
    }
}

fn rename_dialog(entity: Entity, name: String) -> impl Scene {
    let title = format!("Rename {name}");
    bsn! {
        @FeathersDialog {
            @width: px(420),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption(title)
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @FeathersTextInputContainer
                    Children [
                        @FeathersTextInput
                        RenameInput({name})
                        on(move |mut key: On<FocusedInput<KeyboardInput>>, mut commands: Commands| {
                            let is_enter =
                                matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter);
                            if is_enter && key.input.state == ButtonState::Pressed {
                                key.propagate(false);
                                commands.queue(move |world: &mut World| accept(world, entity));
                            }
                        })
                    ]
                    --
                    @label("")
                    RenameProblem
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
                        @caption: bsn! { @caption("Rename") },
                        @variant: ButtonVariant::Primary,
                    }
                    on(move |_: On<Activate>, mut commands: Commands| {
                        commands.queue(move |world: &mut World| accept(world, entity));
                    })
                ]
            }
        }
        RenameDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

/// Fills a new input with the old name, selects it and moves the focus there.
pub(super) fn fill_rename_input(
    mut inputs: Query<(Entity, &RenameInput, &mut EditableText), Added<RenameInput>>,
    mut focus: ResMut<InputFocus>,
) {
    for (entity, name, mut text) in &mut inputs {
        text.queue_edit(TextEdit::Insert(name.0.as_str().into()));
        text.queue_edit(TextEdit::SelectAll);
        focus.set(entity, FocusCause::Navigated);
    }
}

fn accept(world: &mut World, entity: Entity) {
    let mut inputs = world.query_filtered::<&EditableText, With<RenameInput>>();
    let Some(name) = inputs.iter(world).next().map(EditableText::value) else {
        return;
    };
    let args = OperationArgs::new()
        .with("entity", entity)
        .with("name", String::from(name.to_string().trim()));
    if let Ok(OperationOutcome::Canceled) = world.run_operation_with::<RenameEntity>(args) {
        let mut problems = world.query_filtered::<&mut Text, With<RenameProblem>>();
        for mut problem in problems.iter_mut(world) {
            problem.0 = NOT_A_NAME.into();
        }
        return;
    }
    let mut dialogs = world.query_filtered::<Entity, With<RenameDialog>>();
    for dialog in dialogs.iter(world).collect::<Vec<_>>() {
        world.despawn(dialog);
    }
}
