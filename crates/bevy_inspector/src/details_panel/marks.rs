//! Showing which fields have a value of their own, and the button that resets or sets a field.

use alloc::{format, string::String, vec::Vec};

use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    component::Component,
    entity::Entity,
    event::EntityEvent,
    hierarchy::ChildOf,
    observer::On,
    reflect::ReflectComponent,
    system::{Commands, Query, Res},
    world::World,
};
use bevy_feathers::{
    constants::icons,
    controls::{ButtonVariant, FeathersToolButton},
    display::{caption, icon},
    theme::{ThemeTextColor, ThemeToken},
    tokens,
};
use bevy_reflect::Reflect;
use bevy_scene::{bsn, on, Scene};
use bevy_ui::{px, Node, UiRect};
use bevy_ui_widgets::{popover::PopoverSide, Activate};

use super::{
    rows::spawn_child_scene, ComponentDetails, ComponentNotes, DetailsIndex, FieldEntry,
    InspectorField,
};
use crate::{
    entity_tree::InspectorUi,
    operation_tooltip::{described_tooltip, TooltipParts},
    InspectorSource,
};

/// Whether a field has a value of its own, in something that leaves out the fields it does not
/// change, such as an entity of a scene file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum FieldMark {
    /// The panel shows no difference between fields that are set and those that are not.
    #[default]
    None,
    /// The field has a value of its own. The row has a button that resets it.
    Set,
    /// The field has its default. The label of the row is dimmed.
    Default,
    /// The field has to be set and is not. The row has a button that sets it.
    Missing,
}

/// A request to give a field a value of its own, or to reset it to its default.
///
/// The details panel does not handle this itself. The observer of a tool that uses [`FieldMark`]
/// does.
#[derive(EntityEvent, Debug, Clone)]
pub struct FieldMarkEdit {
    /// The inspected entity holding the component.
    #[event_target]
    pub entity: Entity,
    /// The world the inspected entity is from.
    pub source: InspectorSource,
    /// The key of the component.
    pub component: String,
    /// The path of the field within the component, in [`bevy_reflect::GetPath`] syntax.
    pub path: String,
    /// Whether the field is set. It is reset otherwise.
    pub set: bool,
    /// The other selected entities, for which the field is changed too.
    pub others: Vec<Entity>,
}

/// The button of a field row that sends a [`FieldMarkEdit`].
#[derive(Component, Debug, Clone, Reflect)]
#[reflect(Component, Debug, Clone)]
pub struct InspectorFieldMark {
    /// Whether the button sets the field. It resets the field otherwise.
    pub set: bool,
}

/// The parts of a field row that show its [`FieldMark`].
#[derive(Debug, Clone, Copy)]
pub(super) struct MarkWidget {
    label: Option<Entity>,
    pub(super) button: Option<Entity>,
    shown: FieldMark,
}

/// Adds the button for the mark of `entry` to the end of `row`, whose label is `label`.
pub(super) fn spawn_mark(
    world: &mut World,
    row: Entity,
    label: Option<Entity>,
    component: &ComponentDetails,
    entry: &FieldEntry,
) -> Option<MarkWidget> {
    let button = match entry.mark {
        FieldMark::None => return None,
        FieldMark::Missing => spawn_child_scene(world, row, set_button()),
        FieldMark::Set | FieldMark::Default => spawn_child_scene(world, row, reset_button()),
    };
    if let Some(button) = button {
        world.entity_mut(button).insert((
            InspectorFieldMark {
                set: entry.mark == FieldMark::Missing,
            },
            InspectorField {
                component: component.key.clone(),
                path: entry.path.clone(),
            },
            ChildOf(row),
        ));
    }
    let widget = MarkWidget {
        label,
        button,
        shown: entry.mark,
    };
    show(world, &widget);
    Some(widget)
}

/// Shows `mark` in the row that `widget` is part of.
pub(super) fn update_mark(world: &mut World, widget: &mut MarkWidget, mark: FieldMark) {
    if widget.shown != mark {
        widget.shown = mark;
        show(world, widget);
    }
}

fn show(world: &mut World, widget: &MarkWidget) {
    if let Some(label) = widget.label {
        world
            .entity_mut(label)
            .insert(ThemeTextColor(label_color(widget.shown)));
    }
    if let Some(button) = widget.button {
        world.entity_mut(button).insert(match widget.shown {
            FieldMark::Default => Visibility::Hidden,
            _ => Visibility::Inherited,
        });
    }
}

fn label_color(mark: FieldMark) -> ThemeToken {
    match mark {
        FieldMark::Default => tokens::TEXT_DIM,
        FieldMark::Missing => tokens::TEXT_ACCENT,
        FieldMark::Set | FieldMark::None => tokens::TEXT_MAIN,
    }
}

fn reset_button() -> impl Scene {
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @icon(icons::X) },
            @variant: ButtonVariant::Plain,
        }
        Node {
            width: px(16),
            min_width: px(16),
            height: px(16),
            padding: UiRect::all(px(0)),
            flex_shrink: 0.0,
        }
        @described_tooltip(PopoverSide::Top, reset_tooltip)
        on(change_mark)
    }
}

pub(super) fn reset_tooltip(_: Entity, world: &World) -> TooltipParts {
    let selection = &world.resource::<DetailsIndex>().selection;
    let notes = world.get_resource::<ComponentNotes>();
    let notes = notes.filter(|notes| notes.entity.is_some() && notes.entity == *selection);
    let value = notes.and_then(|notes| notes.reset_to.as_deref());
    TooltipParts {
        label: Some(format!("Reset to {}", value.unwrap_or("default"))),
        ..Default::default()
    }
}

fn set_button() -> impl Scene {
    bsn! {
        InspectorUi
        @FeathersToolButton {
            @caption: bsn! { @caption("Set") },
        }
        Node {
            height: px(18),
            flex_shrink: 0.0,
        }
        @described_tooltip(PopoverSide::Top, |_, _| TooltipParts {
            label: Some("Set a value".into()),
            description: Some("This field has no default".into()),
            ..Default::default()
        })
        on(change_mark)
    }
}

fn change_mark(
    activate: On<Activate>,
    buttons: Query<(&InspectorFieldMark, &InspectorField)>,
    index: Res<DetailsIndex>,
    mut commands: Commands,
) {
    let (Ok((button, field)), Some(selection)) =
        (buttons.get(activate.entity), index.selection.clone())
    else {
        return;
    };
    commands.trigger(FieldMarkEdit {
        entity: selection.entity,
        source: selection.source,
        component: String::from(&*field.component.0),
        path: field.path.clone(),
        set: button.set,
        others: index.others.clone(),
    });
}
