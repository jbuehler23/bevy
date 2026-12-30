//! The dialogs for scene files.

use bevy::{
    editor::{cancel_leaving, open_editor_dialog, scene_document::scene_root},
    feathers::{
        controls::{
            ButtonVariant, FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
            FeathersDialogFooter, FeathersDialogHeader, FeathersScrollbar, FeathersTextInput,
            FeathersTextInputContainer,
        },
        display::{caption, label},
    },
    input::keyboard::KeyboardInput,
    input_focus::{AutoFocus, FocusCause, FocusedInput, InputFocus},
    operations::prelude::*,
    prelude::*,
    text::{EditableText, TextEdit},
    ui_widgets::{Activate, ControlOrientation, RequestClose, ScrollArea},
};

use super::{
    disk::{keep_mine, reload_scene},
    save_as, OpenScene, SaveAsError, SceneFile,
};
use crate::project::Project;

/// Marker for the dialog that lists the scene files.
#[derive(Component, Default, Clone)]
pub struct OpenSceneDialog;

pub fn open_dialog(files: Vec<String>) -> impl Scene {
    let text = match files.is_empty() {
        true => "The asset folder has no .bsn files",
        false => "The scenes in the asset folder",
    };
    let rows: Vec<_> = files.into_iter().map(file_row).collect();
    bsn! {
        @FeathersDialog {
            @width: px(520),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Open Scene")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @label(text)
                    --
                    Node
                    Children [
                        #files
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            max_height: px(360),
                            row_gap: px(4),
                            padding: UiRect::right(px(14)),
                            overflow: Overflow::scroll_y(),
                        }
                        ScrollArea
                        Children [
                            {rows}
                        ]
                        --
                        @FeathersScrollbar {
                            @target: #files,
                            @orientation: {ControlOrientation::Vertical}
                        }
                        Node {
                            position_type: PositionType::Absolute,
                            right: px(2),
                            top: px(0),
                            bottom: px(0),
                            width: px(6),
                        }
                    ]
                ]
            }
        }
        OpenSceneDialog
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn file_row(path: String) -> impl Scene {
    let shown = path.clone();
    bsn! {
        @FeathersButton {
            @caption: bsn! { @caption(shown) },
        }
        Node {
            justify_content: JustifyContent::Start,
            flex_shrink: 0.0,
        }
        on(move |_: On<Activate>, mut commands: Commands| {
            commands.run_operation_with::<OpenScene>(OpenScene::args(path.clone()));
        })
    }
}

/// The dialog that asks where to save a scene.
#[derive(Component, Clone, Debug)]
pub struct SaveAsDialog {
    scene: Entity,
    /// The path that the user was told is in use.
    warned: Option<String>,
}

/// The text input for the path, with the one it starts with.
#[derive(Component, Default, Clone)]
pub struct SavePathInput(pub String);

#[derive(Component, Default, Clone)]
struct SaveAsProblem;

#[derive(Component, Default, Clone)]
struct SaveAsCaption;

/// The path a scene without a file had in the asset folder, where it can be saved again.
#[derive(Component)]
pub struct LostPath(pub String);

/// Asks for the path of `scene` in the asset folder and saves it there. Returns the dialog.
pub fn ask_for_path(world: &mut World, scene: Entity) -> Option<Entity> {
    let mut dialogs = world.query::<(Entity, &SaveAsDialog)>();
    let known = dialogs
        .iter(world)
        .find(|(_, dialog)| dialog.scene == scene);
    if let Some((dialog, _)) = known {
        return Some(dialog);
    }
    let known = world.get::<SceneFile>(scene).map(|file| &file.path);
    let lost = world.get::<LostPath>(scene).map(|lost| &lost.0);
    let path = match known.or(lost) {
        Some(path) => path.clone(),
        None if world.resource::<Project>().assets().join("scenes").is_dir() => {
            "scenes/untitled.bsn".to_owned()
        }
        None => "untitled.bsn".to_owned(),
    };
    let dialog = open_editor_dialog(world, save_as_dialog(path))?;
    let warned = None;
    world
        .entity_mut(dialog)
        .insert(SaveAsDialog { scene, warned });
    Some(dialog)
}

fn save_as_dialog(path: String) -> impl Scene {
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Save Scene As")
                    --
                    @FeathersDialogClose
                ]
                --
                @FeathersDialogBody
                Node {
                    row_gap: px(8),
                }
                Children [
                    @label("The path in the asset folder")
                    --
                    @FeathersTextInputContainer
                    Children [
                        @FeathersTextInput
                        SavePathInput({path})
                        on(|mut key: On<FocusedInput<KeyboardInput>>, mut commands: Commands| {
                            let submits = matches!(key.input.key_code, KeyCode::Enter | KeyCode::NumpadEnter);
                            if submits && key.input.state.is_pressed() && !key.input.repeat {
                                key.propagate(false);
                                commands.queue(accept_path);
                            }
                        })
                    ]
                    --
                    @label("")
                    SaveAsProblem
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
                        @caption: bsn! { @caption("Save") SaveAsCaption },
                        @variant: ButtonVariant::Primary,
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(accept_path);
                    })
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

/// Fills a new input with the path it starts with, selects it and moves the focus there.
pub fn fill_path_input(
    mut inputs: Query<(Entity, &SavePathInput, &mut EditableText), Added<SavePathInput>>,
    mut focus: ResMut<InputFocus>,
) {
    for (entity, path, mut text) in &mut inputs {
        text.queue_edit(TextEdit::Insert(path.0.as_str().into()));
        text.queue_edit(TextEdit::SelectAll);
        focus.set(entity, FocusCause::Navigated);
    }
}

/// Saves the scene of the dialog. A file that is in use is replaced only when the user accepts its
/// path a second time.
pub fn accept_path(world: &mut World) {
    let mut inputs = world.query_filtered::<&EditableText, With<SavePathInput>>();
    let mut dialogs = world.query::<(Entity, &SaveAsDialog)>();
    let Some(path) = inputs.iter(world).next().map(EditableText::value) else {
        return;
    };
    let path = path.trim().to_owned();
    let Some((entity, dialog)) = dialogs.iter(world).next() else {
        return;
    };
    let is_warned = dialog.warned.as_ref() == Some(&path);
    let problem = match save_as(world, dialog.scene, &path, is_warned) {
        Ok(()) => {
            world.despawn(entity);
            return;
        }
        Err(problem) => problem,
    };
    let (problem, caption, warned) = match problem {
        SaveAsError::InUse(path_in_use) => (
            format!("{path_in_use} is there already. Its content would be lost."),
            "Replace",
            Some(path),
        ),
        SaveAsError::Failed(problem) => {
            let text = format!("{}. {}", problem.message, problem.details);
            (text, "Save", None)
        }
    };
    if let Some(mut dialog) = world.get_mut::<SaveAsDialog>(entity) {
        dialog.warned = warned;
    }
    let mut problems = world.query_filtered::<&mut Text, With<SaveAsProblem>>();
    for mut text in problems.iter_mut(world) {
        text.0.clone_from(&problem);
    }
    let mut captions = world.query_filtered::<&mut Text, With<SaveAsCaption>>();
    for mut text in captions.iter_mut(world) {
        text.0 = caption.to_owned();
    }
}

/// The dialog that asks what to do with a scene whose file was changed by another program.
#[derive(Component, Clone, Copy, Debug)]
pub struct ChangeDialog {
    scene: Entity,
    /// Whether the user wants to save the scene.
    saves: bool,
}

/// Asks whether to read `scene` from its file again. Returns the dialog.
pub fn ask_about_change(world: &mut World, scene: Entity, saves: bool) -> Option<Entity> {
    let mut dialogs = world.query_filtered::<Entity, With<ChangeDialog>>();
    for dialog in dialogs.iter(world).collect::<Vec<_>>() {
        world.despawn(dialog);
    }
    let path = world.get::<SceneFile>(scene)?.path.clone();
    let dialog = open_editor_dialog(world, change_dialog(&path))?;
    world
        .entity_mut(dialog)
        .insert(ChangeDialog { scene, saves });
    Some(dialog)
}

fn change_dialog(path: &str) -> impl Scene + use<> {
    let message = format!("Another program changed {path}.");
    bsn! {
        @FeathersDialog {
            @width: px(460),
            @contents: bsn_list! {
                @FeathersDialogHeader Children [
                    @caption("Changed on disk")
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
                    @label("Reload shows the file as it is now. Undo brings your changes back.")
                    --
                    @label("Keep Mine keeps your changes, and saving them replaces the file.")
                ]
                --
                @FeathersDialogFooter Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Reload") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer_change(world, true));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Keep Mine") },
                        @variant: ButtonVariant::Primary,
                    }
                    AutoFocus
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| answer_change(world, false));
                    })
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

fn answer_change(world: &mut World, reload: bool) {
    let mut dialogs = world.query::<(Entity, &ChangeDialog)>();
    let Some((dialog, ChangeDialog { scene, saves })) =
        dialogs.iter(world).next().map(|(entity, of)| (entity, *of))
    else {
        return;
    };
    world.despawn(dialog);
    if scene_root(world, scene).is_none() {
        return;
    }
    match reload {
        true => {
            if saves {
                cancel_leaving(world);
            }
            reload_scene(world, scene);
        }
        false => keep_mine(world, scene, saves),
    }
}
