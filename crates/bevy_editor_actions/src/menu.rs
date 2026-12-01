use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    component::Component,
    event::Event,
    observer::On,
    resource::Resource,
    system::{Commands, Query, Res},
};
use bevy_log::debug;
use bevy_platform::collections::HashMap;
use bevy_ui_widgets::{ContextMenuRequest, HasContextMenu};

use crate::{ActionArgs, ActionInfo, ActionParam, EditorAction, EditorActions, RunAction};

/// One entry of a menu whose items run editor actions, such as a menu of the menu bar or a
/// context menu.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionMenuEntry {
    /// An item that runs an editor action.
    Action {
        /// The id of the action to run.
        id: Cow<'static, str>,
        /// The arguments to run it with.
        args: ActionArgs,
        /// The text shown instead of the action's label.
        label: Option<String>,
    },
    /// A line between items.
    Separator,
    /// An item that opens a nested menu.
    Submenu {
        /// The text shown on the item.
        title: String,
        /// The entries of the nested menu.
        entries: Vec<ActionMenuEntry>,
    },
}

impl ActionMenuEntry {
    /// An item that runs `A` with no arguments, labeled with its label.
    pub fn action<A: EditorAction>() -> Self {
        Self::action_by_id(A::ID)
    }

    /// An item that runs the action registered under `id` with no arguments, labeled with its
    /// label.
    pub fn action_by_id(id: impl Into<Cow<'static, str>>) -> Self {
        Self::Action {
            id: id.into(),
            args: ActionArgs::new(),
            label: None,
        }
    }

    /// An item titled `title` that opens a nested menu of `entries`.
    pub fn submenu(
        title: impl Into<String>,
        entries: impl IntoIterator<Item = ActionMenuEntry>,
    ) -> Self {
        Self::Submenu {
            title: title.into(),
            entries: entries.into_iter().collect(),
        }
    }

    /// Sets the arguments an item runs its action with. Other entries are returned unchanged.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        if let Self::Action { args: old, .. } = &mut self {
            *old = args;
        }
        self
    }

    /// Sets the text an item shows instead of its action's label. Other entries are returned
    /// unchanged.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        if let Self::Action { label: old, .. } = &mut self {
            *old = Some(label.into());
        }
        self
    }
}

/// An [`ActionMenuEntry`] with its label and arguments filled in, ready to be shown.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionMenuItem {
    /// An item that runs an action when activated.
    Action {
        /// The text shown on the item.
        label: String,
        /// The binding the item runs, which also disables it while the action is unavailable.
        run: RunAction,
    },
    /// A line between items.
    Separator,
    /// An item that opens a nested menu.
    Submenu {
        /// The text shown on the item.
        title: String,
        /// The items of the nested menu.
        items: Vec<ActionMenuItem>,
    },
}

/// Fills in the labels and arguments of `entries`.
///
/// An item without its own label shows the label of its action, or its id when no action is
/// registered under it. An item's own label is also set on its [`RunAction`]. An argument of
/// `target` is added to an item when its action declares a parameter of that name and kind and
/// the item does not set it already. An item whose action still lacks a required argument is left
/// out and logged at debug level, as is a submenu with no items.
pub fn action_menu_items(
    entries: &[ActionMenuEntry],
    actions: &EditorActions,
    target: &ActionArgs,
) -> Vec<ActionMenuItem> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            ActionMenuEntry::Action { id, args, label } => {
                let info = actions.get(id);
                let args = merged_args(args, target, info);
                if let Some(missing) = info.and_then(|info| missing_parameter(info, &args)) {
                    debug!("left out menu item `{id}`: no argument for its parameter `{missing}`");
                    return None;
                }
                let mut run = RunAction::by_id(id.clone()).with_args(args);
                if let Some(label) = label {
                    run = run.with_label(label.clone());
                }
                Some(ActionMenuItem::Action {
                    label: label.clone().unwrap_or_else(|| {
                        info.map_or_else(|| id.clone().into_owned(), |info| info.label().into())
                    }),
                    run,
                })
            }
            ActionMenuEntry::Separator => Some(ActionMenuItem::Separator),
            ActionMenuEntry::Submenu { title, entries } => {
                let items = action_menu_items(entries, actions, target);
                (!items.is_empty()).then(|| ActionMenuItem::Submenu {
                    title: title.clone(),
                    items,
                })
            }
        })
        .collect()
}

fn merged_args(args: &ActionArgs, target: &ActionArgs, info: Option<&ActionInfo>) -> ActionArgs {
    let mut merged = args.clone();
    let Some(info) = info else {
        return merged;
    };
    for (name, value) in target.iter() {
        let declared = info
            .parameters()
            .iter()
            .any(|param| param.name() == name && param.kind().accepts(value));
        if declared && merged.get(name).is_none() {
            merged.set(String::from(name), value.clone());
        }
    }
    merged
}

fn missing_parameter<'a>(info: &'a ActionInfo, args: &ActionArgs) -> Option<&'a str> {
    info.parameters()
        .iter()
        .find(|param| param.is_required() && args.get(param.name()).is_none())
        .map(ActionParam::name)
}

/// The context menus whose items run editor actions, by context name, such as
/// `"inspector.entity"`.
///
/// Add entries with
/// [`add_context_menu_entry`](ActionContextMenuAppExt::add_context_menu_entry). An
/// [`ActionContextMenu`] opens the menu of its context.
#[derive(Resource, Debug, Default)]
pub struct ActionContextMenus {
    contexts: HashMap<String, Vec<ActionMenuEntry>>,
}

impl ActionContextMenus {
    /// The entries of `context`, in the order they are shown.
    pub fn entries(&self, context: &str) -> &[ActionMenuEntry] {
        self.contexts.get(context).map_or(&[], Vec::as_slice)
    }

    /// Adds `entry` as the last entry of `context`.
    pub fn push(&mut self, context: impl Into<String>, entry: ActionMenuEntry) -> &mut Self {
        self.contexts.entry(context.into()).or_default().push(entry);
        self
    }
}

/// Adds entries to [`ActionContextMenus`] on an [`App`].
pub trait ActionContextMenuAppExt {
    /// Adds `entry` as the last entry of the context menu `context`.
    fn add_context_menu_entry(
        &mut self,
        context: impl Into<String>,
        entry: ActionMenuEntry,
    ) -> &mut Self;
}

impl ActionContextMenuAppExt for App {
    fn add_context_menu_entry(
        &mut self,
        context: impl Into<String>,
        entry: ActionMenuEntry,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ActionContextMenus>()
            .push(context, entry);
        self
    }
}

/// Opens the context menu registered under [`context`](Self::context) in
/// [`ActionContextMenus`] for the entity it is on, with [`args`](Self::args) as the target
/// arguments of its items.
#[derive(Component, Clone, Debug, PartialEq)]
#[require(HasContextMenu)]
pub struct ActionContextMenu {
    /// The name of the context menu.
    pub context: Cow<'static, str>,
    /// The arguments that describe what the menu is for, such as `entity` or `key`.
    pub args: ActionArgs,
}

impl ActionContextMenu {
    /// Opens the menu of `context` with no target arguments.
    pub fn new(context: impl Into<Cow<'static, str>>) -> Self {
        Self {
            context: context.into(),
            args: ActionArgs::new(),
        }
    }

    /// Sets the target arguments.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        self.args = args;
        self
    }
}

/// Triggered when an [`ActionContextMenu`] asks for its menu and its context has items to show.
///
/// The code that draws menus observes it and spawns the popup.
#[derive(Event, Clone, Debug, PartialEq)]
pub struct ShowActionContextMenu {
    /// The request from the entity with the [`ActionContextMenu`].
    pub request: ContextMenuRequest,
    /// The items of the menu.
    pub items: Vec<ActionMenuItem>,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<ActionContextMenus>()
        .add_observer(request_action_context_menu);
}

fn request_action_context_menu(
    request: On<ContextMenuRequest>,
    targets: Query<&ActionContextMenu>,
    menus: Res<ActionContextMenus>,
    actions: Res<EditorActions>,
    mut commands: Commands,
) {
    let Ok(target) = targets.get(request.entity) else {
        return;
    };
    let items = action_menu_items(menus.entries(&target.context), &actions, &target.args);
    if items.is_empty() {
        return;
    }
    commands.trigger(ShowActionContextMenu {
        request: request.event().clone(),
        items,
    });
}
