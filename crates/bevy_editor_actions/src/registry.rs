use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_ecs::{
    resource::Resource,
    system::{In, SystemId},
};
use bevy_platform::collections::HashMap;

use crate::{ActionArgs, ActionParam, ActionResult, EditorAction};

/// The registered editor actions, in registration order.
///
/// Add actions with [`register_editor_action`](crate::EditorActionsAppExt::register_editor_action)
/// or [`register_editor_action_with`](crate::EditorActionsAppExt::register_editor_action_with).
#[derive(Resource, Default)]
pub struct EditorActions {
    entries: Vec<ActionEntry>,
    index: HashMap<Cow<'static, str>, usize>,
}

/// The descriptive part of a registered action, for menus and listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionInfo {
    id: Cow<'static, str>,
    label: Cow<'static, str>,
    description: Cow<'static, str>,
    parameters: Cow<'static, [ActionParam]>,
}

impl ActionInfo {
    /// Creates info with an empty description and no parameters.
    pub fn new(id: impl Into<Cow<'static, str>>, label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: Cow::Borrowed(""),
            parameters: Cow::Borrowed(&[]),
        }
    }

    /// The info declared by `A`.
    pub fn of<A: EditorAction>() -> Self {
        Self::new(A::ID, A::LABEL)
            .with_description(A::DESCRIPTION)
            .with_parameters(A::PARAMETERS)
    }

    /// Sets the description.
    pub fn with_description(mut self, description: impl Into<Cow<'static, str>>) -> Self {
        self.description = description.into();
        self
    }

    /// Sets the declared parameters.
    pub fn with_parameters(mut self, parameters: impl Into<Cow<'static, [ActionParam]>>) -> Self {
        self.parameters = parameters.into();
        self
    }

    /// The unique dotted id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The short name shown in buttons and menus.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The longer text shown in tooltips and listings.
    pub fn description(&self) -> &str {
        &self.description
    }

    /// The arguments the action accepts.
    pub fn parameters(&self) -> &[ActionParam] {
        &self.parameters
    }

    pub(crate) fn id_cow(&self) -> &Cow<'static, str> {
        &self.id
    }
}

pub(crate) struct ActionEntry {
    pub(crate) info: ActionInfo,
    pub(crate) run: SystemId<In<ActionArgs>, ActionResult>,
    pub(crate) available: Option<SystemId<In<ActionArgs>, bool>>,
    pub(crate) reason: Option<SystemId<In<ActionArgs>, Option<String>>>,
}

impl EditorActions {
    /// Returns the action registered under `id`.
    pub fn get(&self, id: &str) -> Option<&ActionInfo> {
        self.entry(id).map(|entry| &entry.info)
    }

    /// Returns true if an action is registered under `id`.
    pub fn contains(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// Iterates over the registered actions in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &ActionInfo> {
        self.entries.iter().map(|entry| &entry.info)
    }

    /// The number of registered actions.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if no actions are registered.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn entry(&self, id: &str) -> Option<&ActionEntry> {
        self.index.get(id).map(|&index| &self.entries[index])
    }

    pub(crate) fn insert(&mut self, entry: ActionEntry) -> Option<ActionEntry> {
        match self.index.get(entry.info.id()) {
            Some(&index) => Some(core::mem::replace(&mut self.entries[index], entry)),
            None => {
                self.index
                    .insert(entry.info.id_cow().clone(), self.entries.len());
                self.entries.push(entry);
                None
            }
        }
    }

    pub(crate) fn remove(&mut self, id: &str) -> Option<ActionEntry> {
        let index = self.index.remove(id)?;
        let entry = self.entries.remove(index);
        for (position, moved) in self.entries.iter().enumerate().skip(index) {
            if let Some(slot) = self.index.get_mut(moved.info.id()) {
                *slot = position;
            }
        }
        Some(entry)
    }
}
