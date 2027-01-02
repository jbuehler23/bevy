//! The dialog that lists what is changed on a placed scene.

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::prelude::*;
use bevy_feathers::{
    controls::{
        FeathersButton, FeathersDialog, FeathersDialogBody, FeathersDialogClose,
        FeathersDialogFooter, FeathersDialogHeader, FeathersScrollbar,
    },
    display::{caption, label, label_dim},
};
use bevy_operations::prelude::*;
use bevy_scene::prelude::*;
use bevy_scene_document::{IncludeChange, SceneNode};
use bevy_ui::{
    px, widget::Text, AlignItems, Display, FlexDirection, JustifyContent, Node, Overflow,
    PositionType, UiRect,
};
use bevy_ui_widgets::{Activate, ControlOrientation, RequestClose, ScrollArea};

use super::{
    change_args, change_name, count_placed, placed_changes, placed_path, ApplyToFile, ResetToFile,
};
use crate::{
    open_editor_dialog,
    scene::{operations::label_of, SceneChanged},
};

/// The longest value that a row shows in full.
const VALUE_LENGTH: usize = 60;

/// The dialog, with the placed scene it is about.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct ChangesDialog(Entity);

/// The list in the dialog, with the changes it shows.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct ChangesList(Option<Vec<IncludeChange>>);

/// The text above the list.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct ChangesNote;

/// The text below the list, with why a change was not applied.
#[derive(Component, Clone, Debug, Default)]
struct ChangesProblem;

/// The row with the buttons for all changes.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct AllChanges;

/// One line about a change, such as `PointLight intensity: 800.0 -> 1200.0`.
pub(super) fn describe(world: &World, change: &IncludeChange) -> String {
    format!("{}: {}", change_name(world, change), values_of(change))
}

fn values_of(change: &IncludeChange) -> String {
    match &change.old {
        Some(old) => format!("{old} -> {}", change.new),
        None => format!("added, {}", change.new),
    }
}

fn shortened(text: &str) -> String {
    match text.char_indices().nth(VALUE_LENGTH) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

pub(super) fn open_dialog(world: &mut World, entity: Entity) {
    let mut dialogs = world.query_filtered::<Entity, With<ChangesDialog>>();
    for dialog in dialogs.iter(world).collect::<Vec<_>>() {
        world.despawn(dialog);
    }
    let title = format!("Changes of {}", label_of(world, entity));
    if let Some(dialog) = open_editor_dialog(world, changes_dialog(title)) {
        world.entity_mut(dialog).insert(ChangesDialog(entity));
    }
}

fn changes_dialog(title: String) -> impl Scene {
    bsn! {
        @FeathersDialog {
            @width: px(620),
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
                    @label("")
                    ChangesNote
                    --
                    Node
                    Children [
                        #changes
                        ChangesList
                        Node {
                            flex_direction: FlexDirection::Column,
                            flex_grow: 1.0,
                            max_height: px(360),
                            row_gap: px(4),
                            padding: UiRect::right(px(14)),
                            overflow: Overflow::scroll_y(),
                        }
                        ScrollArea
                        --
                        @FeathersScrollbar {
                            @target: #changes,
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
                    --
                    @label("")
                    ChangesProblem
                ]
                --
                @FeathersDialogFooter
                AllChanges
                Children [
                    @FeathersButton {
                        @caption: bsn! { @caption("Reset All") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| run(world, ResetToFile::ID, None));
                    })
                    --
                    @FeathersButton {
                        @caption: bsn! { @caption("Apply All to File") },
                    }
                    on(|_: On<Activate>, mut commands: Commands| {
                        commands.queue(|world: &mut World| run(world, ApplyToFile::ID, None));
                    })
                ]
            }
        }
        on(|close: On<RequestClose>, mut commands: Commands| {
            commands.entity(close.event_target()).despawn();
        })
    }
}

/// Runs an operation for one change, or for all of them, and shows why it did nothing.
fn run(world: &mut World, operation: &str, args: Option<OperationArgs>) {
    let mut dialogs = world.query::<&ChangesDialog>();
    let Some(ChangesDialog(entity)) = dialogs.iter(world).next().copied() else {
        return;
    };
    let args = args.unwrap_or_else(|| OperationArgs::new().with("entity", entity));
    let problem = match world.run_operation_for_reply(operation, args) {
        Ok((_, reply)) => reply.problem.unwrap_or_default(),
        Err(error) => error.to_string(),
    };
    let mut problems = world.query_filtered::<&mut Text, With<ChangesProblem>>();
    for mut text in problems.iter_mut(world) {
        text.0.clone_from(&problem);
    }
}

/// Whether the dialog is open and may show something else than the scene has.
pub(super) fn is_outdated(
    dialogs: Query<Ref<ChangesDialog>>,
    changed: Query<(), SceneChanged>,
    removed: RemovedComponents<SceneNode>,
) -> bool {
    let has_changed = || !changed.is_empty() || !removed.is_empty();
    dialogs
        .iter()
        .any(|dialog| dialog.is_added() || has_changed())
}

/// Keeps the list as the scene is, and closes the dialog when its entity is no placed scene.
pub(super) fn update_dialog(
    world: &mut World,
    dialogs: &mut QueryState<(Entity, &ChangesDialog)>,
    lists: &mut QueryState<(Entity, &ChangesList)>,
    notes: &mut QueryState<&mut Text, With<ChangesNote>>,
    footers: &mut QueryState<&mut Node, With<AllChanges>>,
) {
    let Some((dialog, &ChangesDialog(entity))) = dialogs.iter(world).next() else {
        return;
    };
    let Some(path) = placed_path(world, entity) else {
        world.despawn(dialog);
        return;
    };
    let changes = placed_changes(world, entity);
    let note = match &changes {
        None => format!("{path} is not loaded"),
        Some(changes) => {
            let places = match count_placed(world, entity, &path) {
                1 => "1 place".into(),
                count => format!("{count} places"),
            };
            let what = match changes.len() {
                0 => "Nothing is changed from",
                _ => "These values are not as in",
            };
            format!("{what} {path}, which this scene uses in {places}.")
        }
    };
    for mut text in notes.iter_mut(world) {
        if text.0 != note {
            text.0.clone_from(&note);
        }
    }
    let changes = changes.unwrap_or_default();
    let display = match changes.is_empty() {
        true => Display::None,
        false => Display::Flex,
    };
    for mut footer in footers.iter_mut(world) {
        if footer.display != display {
            footer.display = display;
        }
    }
    let Ok((list, shown)) = lists.single(world) else {
        return;
    };
    if shown.0.as_ref() != Some(&changes) {
        let rows = changes.iter().map(|change| {
            let args = change_args(world, entity, change);
            change_row(change_name(world, change), values_of(change), args)
        });
        let rows = rows.collect::<Vec<_>>();
        world
            .commands()
            .entity(list)
            .despawn_related::<Children>()
            .insert(ChangesList(Some(changes)))
            .queue_spawn_related_scenes::<Children>(rows);
        world.flush();
    }
}

fn change_row(name: String, values: String, args: OperationArgs) -> Box<dyn Scene> {
    let (reset, apply) = (args.clone(), args);
    let values = shortened(&values);
    Box::new(bsn! {
        Node {
            align_items: AlignItems::Center,
            justify_content: JustifyContent::SpaceBetween,
            column_gap: px(8),
            flex_shrink: 0.0,
        }
        Children [
            Node {
                flex_direction: FlexDirection::Column,
                flex_grow: 1.0,
                flex_basis: px(0),
                min_width: px(0),
                row_gap: px(2),
                overflow: Overflow::clip(),
            }
            Children [
                @label(name)
                --
                @label_dim(values)
            ]
            --
            @FeathersButton {
                @caption: bsn! { @caption("Reset") },
            }
            Node { flex_shrink: 0.0 }
            on(move |_: On<Activate>, mut commands: Commands| {
                let args = reset.clone();
                commands.queue(|world: &mut World| run(world, ResetToFile::ID, Some(args)));
            })
            --
            @FeathersButton {
                @caption: bsn! { @caption("Apply to File") },
            }
            Node { flex_shrink: 0.0 }
            on(move |_: On<Activate>, mut commands: Commands| {
                let args = apply.clone();
                commands.queue(|world: &mut World| run(world, ApplyToFile::ID, Some(args)));
            })
        ]
    })
}
