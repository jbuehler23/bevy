//! The color of the names of components and fields that an app has something to say about.

use alloc::{string::String, vec::Vec};

use bevy_ecs::{component::Component, entity::Entity, resource::Resource, world::World};
use bevy_feathers::{
    controls::FeathersTooltipContent,
    theme::{ThemeTextColor, ThemeToken},
    tokens,
};
use bevy_platform::collections::HashMap;
use bevy_ui_widgets::{popover::PopoverSide, Tooltip};

use super::{
    rows::{descendant_with, FieldName},
    sync::InspectorDetailsName,
    ComponentKey, DetailsIndex,
};
use crate::{
    operation_tooltip::{tooltip_bundle, TooltipParts},
    InspectableEntity,
};

/// What an app has to say about a component, such as that its value was changed. The name of the
/// component has the color of changed values then.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNote {
    /// The first line of the tooltip of the name, one word if possible.
    pub text: String,
    /// The rest of the tooltip.
    pub description: String,
    /// The paths of the fields whose names have the color too. An empty path stands for all fields.
    pub fields: Vec<String>,
}

impl ComponentNote {
    fn is_about(&self, field: &str) -> bool {
        let mut fields = self.fields.iter();
        fields.any(|changed| is_within(changed, field) || is_within(field, changed))
    }
}

/// Whether `path` is `parent` or a part of it.
fn is_within(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| parent.is_empty() || rest.is_empty() || rest.starts_with(['.', '[']))
}

/// The notes about the components of one entity.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentNotes {
    /// The entity that the notes are about. They show while it is selected.
    pub entity: Option<InspectableEntity>,
    /// The note of each component that has one.
    pub notes: HashMap<ComponentKey, ComponentNote>,
    /// What a field has after it is reset, if that is not its default.
    pub reset_to: Option<String>,
}

/// The note of the component whose name this is.
#[derive(Component)]
struct ShownNote(ComponentNote);

/// The color that the name of a changed field has otherwise.
#[derive(Component)]
struct OwnColor(ThemeToken);

/// Brings the names in the headers in line with the [`ComponentNotes`].
pub(super) fn show_notes(world: &mut World) {
    let index = world.resource::<DetailsIndex>();
    let notes = world.get_resource::<ComponentNotes>();
    let notes = notes.filter(|notes| notes.entity.is_some() && notes.entity == index.selection);
    let changed = index.groups.iter().filter_map(|(key, group)| {
        let name = descendant_with::<InspectorDetailsName>(world, group.header?)?;
        let note = notes.and_then(|notes| notes.notes.get(key));
        let shown = world.get::<ShownNote>(name).map(|shown| &shown.0);
        (shown != note).then(|| (name, note.cloned()))
    });
    for (name, note) in changed.collect::<Vec<_>>() {
        let mut name = world.entity_mut(name);
        match note {
            Some(note) => name.insert((
                ThemeTextColor(tokens::TEXT_CHANGED),
                ShownNote(note),
                tooltip_bundle(PopoverSide::Bottom, false, tooltip_parts),
            )),
            None => name.insert(ThemeTextColor(tokens::LISTROW_TEXT)).remove::<(
                ShownNote,
                Tooltip,
                FeathersTooltipContent,
            )>(),
        };
    }
    show_changed_fields(world);
}

fn show_changed_fields(world: &mut World) {
    let mut names = world.query::<(
        Entity,
        &FieldName,
        Option<&ThemeTextColor>,
        Option<&OwnColor>,
    )>();
    let selection = world.resource::<DetailsIndex>().selection.as_ref();
    let notes = world.get_resource::<ComponentNotes>();
    let notes = notes.filter(|notes| notes.entity.is_some() && notes.entity.as_ref() == selection);
    let changed = names.iter(world).filter_map(|(name, field, color, own)| {
        let note = notes.and_then(|notes| notes.notes.get(&field.0));
        let is_changed = note.is_some_and(|note| note.is_about(&field.1));
        let color = color.map_or(tokens::TEXT_MAIN, |color| color.0.clone());
        match own {
            None if is_changed => Some((name, tokens::TEXT_CHANGED, Some(OwnColor(color)))),
            Some(own) if !is_changed => Some((name, own.0.clone(), None)),
            _ => None,
        }
    });
    for (name, color, own) in changed.collect::<Vec<_>>() {
        let mut name = world.entity_mut(name);
        name.insert(ThemeTextColor(color));
        match own {
            Some(own) => name.insert(own),
            None => name.remove::<OwnColor>(),
        };
    }
}

fn tooltip_parts(name: Entity, world: &World) -> TooltipParts {
    let note = world.get::<ShownNote>(name);
    TooltipParts {
        label: note.map(|note| note.0.text.clone()),
        description: note.map(|note| note.0.description.clone()),
        ..Default::default()
    }
}
