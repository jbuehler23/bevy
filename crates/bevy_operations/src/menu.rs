//! Menus and context menus whose items run operations.

use alloc::{borrow::Cow, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    component::Component,
    event::Event,
    observer::On,
    resource::Resource,
    system::{Commands, Query, Res},
};
use bevy_platform::collections::HashMap;
use bevy_ui_widgets::{ContextMenuRequest, HasContextMenu};
use log::debug;

use crate::{
    args::OperationArgs,
    operation::{Operation, OperationParam},
    registry::{OperationInfo, Operations},
    ui::RunOperation,
};

/// One entry of a menu whose items run operations, such as a menu of the menu bar or a
/// context menu.
#[derive(Clone, Debug, PartialEq)]
pub enum OperationMenuEntry {
    /// An item that runs an operation.
    Operation {
        /// The id of the operation to run.
        id: Cow<'static, str>,
        /// The arguments to run it with.
        args: OperationArgs,
        /// The text shown instead of the operation's label.
        label: Option<String>,
    },
    /// A line between items.
    Separator,
    /// An item that opens a nested menu.
    Submenu {
        /// The text shown on the item.
        title: String,
        /// The entries of the nested menu.
        entries: Vec<OperationMenuEntry>,
    },
}

impl OperationMenuEntry {
    /// An item that runs `A` with no arguments, labeled with its label.
    pub fn operation<A: Operation>() -> Self {
        Self::operation_by_id(A::ID)
    }

    /// An item that runs the operation registered under `id` with no arguments, labeled with its
    /// label.
    pub fn operation_by_id(id: impl Into<Cow<'static, str>>) -> Self {
        Self::Operation {
            id: id.into(),
            args: OperationArgs::new(),
            label: None,
        }
    }

    /// An item titled `title` that opens a nested menu of `entries`.
    pub fn submenu(
        title: impl Into<String>,
        entries: impl IntoIterator<Item = OperationMenuEntry>,
    ) -> Self {
        Self::Submenu {
            title: title.into(),
            entries: entries.into_iter().collect(),
        }
    }

    /// Sets the arguments an item runs its operation with. Other entries are returned unchanged.
    pub fn with_args(mut self, args: OperationArgs) -> Self {
        if let Self::Operation { args: old, .. } = &mut self {
            *old = args;
        }
        self
    }

    /// Sets the text an item shows instead of its operation's label. Other entries are returned
    /// unchanged.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        if let Self::Operation { label: old, .. } = &mut self {
            *old = Some(label.into());
        }
        self
    }
}

/// An [`OperationMenuEntry`] with its label and arguments filled in, ready to be shown.
#[derive(Clone, Debug, PartialEq)]
pub enum OperationMenuItem {
    /// An item that runs an operation when activated.
    Operation {
        /// The text shown on the item.
        label: String,
        /// The binding the item runs, which also disables it while the operation is unavailable.
        run: RunOperation,
    },
    /// A line between items.
    Separator,
    /// An item that opens a nested menu.
    Submenu {
        /// The text shown on the item.
        title: String,
        /// The items of the nested menu.
        items: Vec<OperationMenuItem>,
    },
}

/// Fills in the labels and arguments of `entries`.
///
/// An item without its own label shows the label of its operation, or its id when no operation is
/// registered under it. An argument of
/// `target` is added to an item when its operation declares a parameter of that name and type and
/// the item does not set it already. An item whose operation still lacks a required argument is left
/// out and logged at debug level, as is a submenu with no items.
pub fn operation_menu_items(
    entries: &[OperationMenuEntry],
    operations: &Operations,
    target: &OperationArgs,
) -> Vec<OperationMenuItem> {
    entries
        .iter()
        .filter_map(|entry| match entry {
            OperationMenuEntry::Operation { id, args, label } => {
                let info = operations.get(id);
                let args = merged_args(args, target, info);
                if let Some(missing) = info.and_then(|info| missing_parameter(info, &args)) {
                    debug!("left out menu item `{id}`: no argument for its parameter `{missing}`");
                    return None;
                }
                let run = RunOperation::by_id(id.clone()).with_args(args);
                Some(OperationMenuItem::Operation {
                    label: label.clone().unwrap_or_else(|| {
                        info.map_or_else(|| id.clone().into_owned(), |info| info.label().into())
                    }),
                    run,
                })
            }
            OperationMenuEntry::Separator => Some(OperationMenuItem::Separator),
            OperationMenuEntry::Submenu { title, entries } => {
                let items = operation_menu_items(entries, operations, target);
                (!items.is_empty()).then(|| OperationMenuItem::Submenu {
                    title: title.clone(),
                    items,
                })
            }
        })
        .collect()
}

fn merged_args(
    args: &OperationArgs,
    target: &OperationArgs,
    info: Option<&OperationInfo>,
) -> OperationArgs {
    let mut merged = args.clone();
    let Some(info) = info else {
        return merged;
    };
    for (name, value) in target.iter() {
        let declared = info.parameters().iter().any(|param| {
            param.name() == name
                && value
                    .get_represented_type_info()
                    .is_some_and(|value| value.type_id() == param.type_info().type_id())
        });
        if declared {
            merged.set_shared(name, target);
        }
    }
    merged
}

fn missing_parameter<'a>(info: &'a OperationInfo, args: &OperationArgs) -> Option<&'a str> {
    info.parameters()
        .iter()
        .find(|param| param.is_required() && args.get_reflect(param.name()).is_none())
        .map(OperationParam::name)
}

/// The context menus whose items run operations, by context name, such as
/// `"inspector.entity"`.
///
/// Add entries with
/// [`add_context_menu_entry`](OperationContextMenuAppExt::add_context_menu_entry). An
/// [`OperationContextMenu`] opens the menu of its context.
#[derive(Resource, Debug, Default)]
pub struct OperationContextMenus {
    contexts: HashMap<String, Vec<OperationMenuEntry>>,
}

impl OperationContextMenus {
    /// The entries of `context`, in the order they are shown.
    pub fn entries(&self, context: &str) -> &[OperationMenuEntry] {
        self.contexts.get(context).map_or(&[], Vec::as_slice)
    }

    /// Adds `entry` as the last entry of `context`.
    pub fn push(&mut self, context: impl Into<String>, entry: OperationMenuEntry) -> &mut Self {
        self.contexts.entry(context.into()).or_default().push(entry);
        self
    }
}

/// Adds entries to [`OperationContextMenus`] on an [`App`].
pub trait OperationContextMenuAppExt {
    /// Adds `entry` as the last entry of the context menu `context`.
    fn add_context_menu_entry(
        &mut self,
        context: impl Into<String>,
        entry: OperationMenuEntry,
    ) -> &mut Self;
}

impl OperationContextMenuAppExt for App {
    fn add_context_menu_entry(
        &mut self,
        context: impl Into<String>,
        entry: OperationMenuEntry,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<OperationContextMenus>()
            .push(context, entry);
        self
    }
}

/// Opens the context menu registered under [`context`](Self::context) in
/// [`OperationContextMenus`] for the entity it is on, with [`args`](Self::args) as the target
/// arguments of its items.
#[derive(Component, Clone, Debug, PartialEq)]
#[require(HasContextMenu)]
pub struct OperationContextMenu {
    /// The name of the context menu.
    pub context: Cow<'static, str>,
    /// The arguments that describe what the menu is for, such as `entity` or `key`.
    pub args: OperationArgs,
}

impl OperationContextMenu {
    /// Opens the menu of `context` with no target arguments.
    pub fn new(context: impl Into<Cow<'static, str>>) -> Self {
        Self {
            context: context.into(),
            args: OperationArgs::new(),
        }
    }

    /// Sets the target arguments.
    pub fn with_args(mut self, args: OperationArgs) -> Self {
        self.args = args;
        self
    }
}

/// Triggered when an [`OperationContextMenu`] asks for its menu and its context has items to show.
///
/// The code that draws menus observes it and spawns the popup.
#[derive(Event, Clone, Debug, PartialEq)]
pub struct ShowOperationContextMenu {
    /// The request from the entity with the [`OperationContextMenu`].
    pub request: ContextMenuRequest,
    /// The items of the menu.
    pub items: Vec<OperationMenuItem>,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<OperationContextMenus>()
        .add_observer(request_operation_context_menu);
}

fn request_operation_context_menu(
    request: On<ContextMenuRequest>,
    targets: Query<&OperationContextMenu>,
    menus: Res<OperationContextMenus>,
    operations: Res<Operations>,
    mut commands: Commands,
) {
    let Ok(target) = targets.get(request.entity) else {
        return;
    };
    let items = operation_menu_items(menus.entries(&target.context), &operations, &target.args);
    if items.is_empty() {
        return;
    }
    commands.trigger(ShowOperationContextMenu {
        request: request.event().clone(),
        items,
    });
}
