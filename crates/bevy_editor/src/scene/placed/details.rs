//! What the details panel shows for a placed scene besides its values.

use alloc::{format, string::String, vec::Vec};

use bevy_app::Propagate;
use bevy_ecs::prelude::*;
use bevy_feathers::{
    constants::{fonts, size},
    controls::FeathersButton,
    display::{caption, icon},
    font_styles::InheritableFont,
    theme::{SurfaceLevel, ThemeContext, ThemedText},
};
use bevy_inspector::{
    details_panel::{ComponentNote, ComponentNotes, DetailsPanelSync},
    icons, InspectableEntity, InspectorSelection, InspectorSource,
};
use bevy_operations::ui::RunOperation;
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_scene_document::{IncludeChange, SceneNode};
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{px, widget::Text, AlignItems, Display, Node, UiRect};

use super::{placed_changes, placed_path, OpenPlacedScene, ShowSceneChanges};
use crate::scene::{hidden_scene_problem, operations::selected, type_path_of, SceneChanged};

/// The placed scene that is selected, as the panels show it.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub(super) struct ShownScene {
    entity: Option<Entity>,
    /// How many values are not those of the file, or `None` if that is not loaded.
    changes: Option<usize>,
    notes: ComponentNotes,
}

/// Marks the values of the selected entity that are not those of the file it is placed from.
pub(super) fn show_changes(
    world: &World,
    selection: Res<InspectorSelection>,
    notes: Option<Res<ComponentNotes>>,
    changed: Query<(), SceneChanged>,
    nodes: Query<(), With<SceneNode>>,
    mut last: Local<Option<Entity>>,
    shown: Res<ShownScene>,
    mut commands: Commands,
) {
    let is_hidden = hidden_scene_problem(world).is_some();
    let entity = selected(&selection).filter(|entity| !is_hidden && nodes.contains(*entity));
    let is_outdated = *last != entity || entity.is_some_and(|entity| changed.contains(entity));
    let new = match is_outdated {
        true => entity.map_or_else(ShownScene::default, |entity| describe(world, entity)),
        false => shown.clone(),
    };
    *last = entity;
    let has_notes = new.entity.is_some() || shown.entity.is_some();
    let is_noted = notes.is_none_or(|notes| *notes == new.notes);
    if !is_hidden && has_notes && !is_noted {
        let notes = new.notes.clone();
        commands.queue(move |world: &mut World| {
            world.insert_resource(notes);
            if let Some(mut sync) = world.get_resource_mut::<DetailsPanelSync>() {
                sync.set_dirty();
            }
        });
    }
    if *shown != new {
        commands.insert_resource(new);
    }
}

fn describe(world: &World, entity: Entity) -> ShownScene {
    let Some(path) = placed_path(world, entity) else {
        return ShownScene::default();
    };
    let changes = placed_changes(world, entity);
    let mut notes = ComponentNotes {
        entity: Some(InspectableEntity::new(entity, InspectorSource::Local)),
        reset_to: Some(format!("the value in {path}")),
        ..Default::default()
    };
    for change in changes.iter().flatten() {
        let Some(key) = type_path_of(world, &change.component) else {
            continue;
        };
        let note = notes.notes.entry(key.as_str().into());
        let note = note.or_insert_with(|| ComponentNote {
            text: match change.old {
                Some(_) => "Changed",
                None => "Added",
            }
            .into(),
            description: format!("Not as in {path}"),
            fields: Vec::new(),
        });
        note.description.push('\n');
        note.description.push_str(&line_of(change));
        note.fields.push(change.path.clone());
    }
    ShownScene {
        entity: Some(entity),
        changes: changes.map(|changes| changes.len()),
        notes,
    }
}

fn line_of(change: &IncludeChange) -> String {
    let values = match &change.old {
        Some(old) => format!("{old} -> {}", change.new),
        None => change.new.clone(),
    };
    match change.path.as_str() {
        "" => values,
        path => format!("{path}: {values}"),
    }
}

/// Marker for the row of buttons above the components of a placed scene.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct PlacedSceneButtons;

/// The text of the button that lists the changes.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct ChangesCaption;

/// The row of buttons for a placed scene.
pub(crate) fn placed_scene_buttons() -> impl Scene {
    bsn! {
        PlacedSceneButtons
        Node {
            display: Display::None,
            column_gap: px(6),
            margin: UiRect::bottom(px(6)),
            flex_shrink: 0.0,
        }
        Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
        Children [
            @FeathersButton {
                @caption: bsn! {
                    Node {
                        align_items: AlignItems::Center,
                        column_gap: px(6),
                    }
                    Pickable::IGNORE
                    ThemedText
                    Children [
                        @icon(icons::SCENE_VIEW)
                        --
                        @caption("Open Scene")
                    ]
                },
            }
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::SMALL_FONT,
                weight: FontWeight::MEDIUM,
            }
            Node { height: px(26), flex_grow: 1.0 }
            template(|_| Ok(RunOperation::new::<OpenPlacedScene>()))
            --
            @FeathersButton {
                @caption: bsn! { @caption("Changes") ChangesCaption },
            }
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::SMALL_FONT,
                weight: FontWeight::MEDIUM,
            }
            Node { height: px(26), flex_grow: 1.0 }
            template(|_| Ok(RunOperation::new::<ShowSceneChanges>()))
        ]
    }
}

pub(super) fn show_buttons(
    shown: Res<ShownScene>,
    mut rows: Query<&mut Node, With<PlacedSceneButtons>>,
    mut captions: Query<&mut Text, With<ChangesCaption>>,
) {
    let display = match shown.entity {
        Some(_) => Display::Flex,
        None => Display::None,
    };
    for mut node in &mut rows {
        if node.display != display {
            node.display = display;
        }
    }
    let text = match shown.changes {
        None => "Not loaded".into(),
        Some(0) => "No Changes".into(),
        Some(1) => "1 Change".into(),
        Some(count) => format!("{count} Changes"),
    };
    for mut caption in &mut captions {
        if caption.0 != text {
            caption.0.clone_from(&text);
        }
    }
}
