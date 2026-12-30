//! The filter of the details panel.

use alloc::{
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    event::EntityEvent,
    observer::On,
    query::With,
    reflect::{ReflectComponent, ReflectResource},
    resource::Resource,
    system::{Query, Res, ResMut},
    world::World,
};
use bevy_fuzzy::FuzzyPattern;
use bevy_platform::collections::HashSet;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_text::{EditableText, TextEdit, TextEditChange};

use super::{
    rows::{descendants_of, vector_axes},
    CollapseState, ComponentDetails, ComponentKey, FieldEntry,
};

/// The query filtering the details panel.
///
/// While it is blank, the panel shows all components. Otherwise it shows the components whose name
/// fuzzy matches the query (see [`FuzzyPattern`]), and of the others only the fields whose name does.
/// All of them are expanded. Clearing the query collapses those that were collapsed before.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct DetailsFilter(pub String);

/// Marker for the text input holding the [`DetailsFilter`] query.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct DetailsFilterInput;

/// The filter that the panel last applied, and what is collapsed with and without it.
#[derive(Resource, Debug, Default)]
pub struct DetailsFilterState {
    applied: String,
    collapsed: HashSet<ComponentKey>,
    closed_blocks: HashSet<(ComponentKey, String)>,
}

impl DetailsFilterState {
    pub(super) fn is_active(&self) -> bool {
        !self.applied.is_empty()
    }

    /// The state of a component while the panel is filtered.
    pub(super) fn state(&self, key: &ComponentKey) -> CollapseState {
        match self.collapsed.contains(key) {
            true => CollapseState::Collapsed,
            false => CollapseState::Expanded,
        }
    }

    pub(super) fn set_state(&mut self, key: &ComponentKey, state: CollapseState) {
        match state {
            CollapseState::Collapsed => self.collapsed.insert(key.clone()),
            CollapseState::Expanded => self.collapsed.remove(key),
        };
    }

    /// Whether the block of a struct field starts closed.
    pub(super) fn is_block_closed(&self, key: &ComponentKey, path: &str) -> bool {
        !self.is_active()
            && self
                .closed_blocks
                .contains(&(key.clone(), path.to_string()))
    }

    pub(super) fn close_block(&mut self, key: &ComponentKey, path: &str, closed: bool) {
        if self.is_active() {
            return;
        }
        let block = (key.clone(), path.to_string());
        match closed {
            true => self.closed_blocks.insert(block),
            false => self.closed_blocks.remove(&block),
        };
    }

    /// Applies `query`. Returns the components with a closed block if they have to be spawned again,
    /// because the panel is filtered now or no longer is.
    pub(super) fn apply(&mut self, query: String) -> HashSet<ComponentKey> {
        let was_active = self.is_active();
        self.applied = query;
        self.collapsed.clear();
        if was_active == self.is_active() {
            return HashSet::default();
        }
        let blocks = self.closed_blocks.iter();
        blocks.map(|(component, _)| component.clone()).collect()
    }
}

/// The query to apply, if it is not the one that is applied already.
pub(super) fn new_query(world: &World) -> Option<String> {
    let query = world.get_resource::<DetailsFilter>()?.0.trim();
    let applied = &world.resource::<DetailsFilterState>().applied;
    (applied != query).then(|| query.to_string())
}

/// Leaves only what the applied filter matches.
pub(super) fn filter_components(world: &World, components: &mut Vec<ComponentDetails>) {
    let pattern = FuzzyPattern::new(&world.resource::<DetailsFilterState>().applied);
    if pattern.is_empty() {
        return;
    }
    components.retain_mut(|component| {
        if pattern.score(&component.name).is_some() {
            return true;
        }
        filter_fields(&mut component.fields, &pattern);
        !component.fields.is_empty()
    });
}

/// Leaves the fields whose name matches, with the fields inside of them and the ones they are in. The
/// axes of a vector stay together.
fn filter_fields(fields: &mut Vec<FieldEntry>, pattern: &FuzzyPattern) {
    let mut kept = alloc::vec![false; fields.len()];
    let mut index = 0;
    while index < fields.len() {
        let field = &fields[index];
        let end = index + 1 + descendants_of(field, &fields[index + 1..]);
        if pattern.score(&field.label).is_some() {
            kept[index..end].fill(true);
            let mut depth = field.depth;
            for parent in (0..index).rev() {
                if fields[parent].depth < depth {
                    depth = fields[parent].depth;
                    kept[parent] = true;
                }
            }
            index = end;
        } else if vector_axes(field, &fields[index + 1..end]).is_some() {
            index = end;
        } else {
            index += 1;
        }
    }
    let mut kept = kept.into_iter();
    fields.retain(|_| kept.next() == Some(true));
}

/// Observer that copies the filter input's text into [`DetailsFilter`].
pub fn inspector_details_filter_changed(
    change: On<TextEditChange>,
    inputs: Query<&EditableText, With<DetailsFilterInput>>,
    mut filter: ResMut<DetailsFilter>,
) {
    let Ok(input) = inputs.get(change.event_target()) else {
        return;
    };
    let query = input.value();
    if filter.0 != query {
        filter.0 = query.to_string();
    }
}

/// Shows the [`DetailsFilter`] query in the filter inputs when it is set by other means than typing.
pub(crate) fn sync_details_filter_input(
    filter: Res<DetailsFilter>,
    mut inputs: Query<(Ref<DetailsFilterInput>, &mut EditableText)>,
) {
    for (marker, mut input) in &mut inputs {
        if !(filter.is_changed() || marker.is_added()) || input.value() == filter.0 {
            continue;
        }
        if filter.0.is_empty() {
            input.clear();
        } else {
            input.queue_edit(TextEdit::SelectAll);
            input.queue_edit(TextEdit::Insert(filter.0.as_str().into()));
        }
    }
}
