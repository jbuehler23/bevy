use alloc::{format, string::String, vec::Vec};

use bevy_dev_tools::inspection::label_resolution::LabelResolutionRegistry;
use bevy_ecs::{component::Component, entity::Entity, world::World};
use bevy_feathers::{theme::ThemeTextColor, tokens};
use bevy_operations::{OperationArgs, RunOperation};

use super::{
    link::{bind_value_link, unbind_value_link},
    rows::set_text,
    DetailsIndex, FieldValue,
};
use crate::{
    entity_tree::{entity_label, is_inspector_ui},
    operations::SelectEntity,
    InspectableEntity, InspectorSource,
};

#[derive(Component, Clone, Debug, PartialEq, Eq)]
pub(super) struct ShownEntityValue {
    target: Entity,
    text: String,
    state: TargetState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetState {
    Selectable,
    Plain,
    Despawned,
}

pub(super) fn show_entity_value(world: &mut World, value: Entity, target: Entity) {
    let shown = describe(world, target);
    if world.get::<ShownEntityValue>(value) == Some(&shown) {
        return;
    }
    set_text(world, Some(value), shown.text.clone());
    match shown.state {
        TargetState::Selectable => {
            let run = RunOperation::new::<SelectEntity>()
                .with_args(OperationArgs::new().with("entity", target));
            bind_value_link(world, value, run);
        }
        TargetState::Plain | TargetState::Despawned => {
            unbind_value_link(world, value);
            let color = match shown.state {
                TargetState::Despawned => tokens::TEXT_DIM,
                _ => tokens::TEXT_MAIN,
            };
            world.entity_mut(value).insert(ThemeTextColor(color));
        }
    }
    world.entity_mut(value).insert(shown);
}

pub(super) fn refresh_entity_values(world: &mut World) {
    let shown: Vec<(Entity, Entity)> = world
        .resource::<DetailsIndex>()
        .fields
        .values()
        .filter_map(|widget| match widget.value {
            FieldValue::Entity(target) => Some((widget.entity, target)),
            _ => None,
        })
        .collect();
    for (value, target) in shown {
        show_entity_value(world, value, target);
    }
}

fn describe(world: &World, target: Entity) -> ShownEntityValue {
    let selection = world.resource::<DetailsIndex>().selection.clone();
    let shown = |text: String, state| ShownEntityValue {
        target,
        text,
        state,
    };
    if selection
        .as_ref()
        .is_none_or(|selection| selection.source != InspectorSource::Local)
    {
        return shown(target.to_string(), TargetState::Plain);
    }
    if world.get_entity(target).is_err() {
        return shown(format!("{target} (despawned)"), TargetState::Despawned);
    }
    let label = entity_label(
        world,
        world.get_resource::<LabelResolutionRegistry>(),
        target,
    );
    let text = match label == target.to_string() {
        true => label,
        false => format!("{label} ({target})"),
    };
    let selected = selection == Some(InspectableEntity::new(target, InspectorSource::Local));
    let state = match selected || is_inspector_ui(world, target) {
        true => TargetState::Plain,
        false => TargetState::Selectable,
    };
    shown(text, state)
}
