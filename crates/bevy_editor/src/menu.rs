use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    query::With,
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
};
use bevy_editor_actions::{ActionArgs, EditorAction, EditorActions, RunAction};
use bevy_feathers::{
    constants::size,
    controls::{
        ButtonVariant, FeathersMenu, FeathersMenuButton, FeathersMenuDivider, FeathersMenuItem,
        FeathersMenuPopup,
    },
    display::caption,
    font_styles::InheritableFont,
};
use bevy_input_focus::InputFocus;
use bevy_scene::prelude::*;
use bevy_ui::InteractionDisabled;

/// One entry of an [`EditorMenu`].
#[derive(Clone, Debug, PartialEq)]
pub enum EditorMenuEntry {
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
}

impl EditorMenuEntry {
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

    /// Sets the arguments an item runs its action with. A separator is returned unchanged.
    pub fn with_args(mut self, args: ActionArgs) -> Self {
        if let Self::Action { args: old, .. } = &mut self {
            *old = args;
        }
        self
    }

    /// Sets the text an item shows instead of its action's label. A separator is returned
    /// unchanged.
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        if let Self::Action { label: old, .. } = &mut self {
            *old = Some(label.into());
        }
        self
    }
}

/// A top-level menu of the editor's menu bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditorMenu {
    title: String,
    entries: Vec<EditorMenuEntry>,
}

impl EditorMenu {
    /// The title shown on the menu's button.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The entries, in the order they are shown.
    pub fn entries(&self) -> &[EditorMenuEntry] {
        &self.entries
    }

    /// Adds `entry` as the last entry.
    pub fn push(&mut self, entry: EditorMenuEntry) -> &mut Self {
        self.entries.push(entry);
        self
    }
}

/// The menus of the editor's menu bar, in the order they are shown.
///
/// It always holds the standard menus [`FILE`](Self::FILE), [`EDIT`](Self::EDIT),
/// [`DEBUG`](Self::DEBUG), [`PROJECT`](Self::PROJECT) and [`HELP`](Self::HELP), in that order.
/// Other menus go between Project and Help, in the order they are added. The menu bar shows a
/// standard menu with no entries as disabled and leaves out any other menu with no entries. It is
/// rebuilt when this or [`EditorActions`] changes.
#[derive(Resource, Debug)]
pub struct EditorMenus {
    menus: Vec<EditorMenu>,
}

impl Default for EditorMenus {
    fn default() -> Self {
        Self {
            menus: Self::STANDARD
                .into_iter()
                .map(|title| EditorMenu {
                    title: title.into(),
                    entries: Vec::new(),
                })
                .collect(),
        }
    }
}

impl EditorMenus {
    /// The title of the standard File menu.
    pub const FILE: &'static str = "File";
    /// The title of the standard Edit menu.
    pub const EDIT: &'static str = "Edit";
    /// The title of the standard Debug menu.
    pub const DEBUG: &'static str = "Debug";
    /// The title of the standard Project menu.
    pub const PROJECT: &'static str = "Project";
    /// The title of the standard Help menu.
    pub const HELP: &'static str = "Help";
    /// The titles of the standard menus, in the order they are shown.
    pub const STANDARD: [&'static str; 5] = [
        Self::FILE,
        Self::EDIT,
        Self::DEBUG,
        Self::PROJECT,
        Self::HELP,
    ];

    /// Whether `title` is the title of a standard menu.
    pub fn is_standard(title: &str) -> bool {
        Self::STANDARD.contains(&title)
    }

    /// Returns the menu titled `title`, adding an empty one before the Help menu if there is none.
    pub fn menu_mut(&mut self, title: impl Into<String>) -> &mut EditorMenu {
        let title = title.into();
        let index = match self.menus.iter().position(|menu| menu.title == title) {
            Some(index) => index,
            None => {
                let index = self
                    .menus
                    .iter()
                    .position(|menu| menu.title == Self::HELP)
                    .unwrap_or(self.menus.len());
                self.menus.insert(
                    index,
                    EditorMenu {
                        title,
                        entries: Vec::new(),
                    },
                );
                index
            }
        };
        &mut self.menus[index]
    }

    /// Returns the menu titled `title`.
    pub fn get(&self, title: &str) -> Option<&EditorMenu> {
        self.menus.iter().find(|menu| menu.title == title)
    }

    /// Every menu, in the order they are shown.
    pub fn iter(&self) -> impl Iterator<Item = &EditorMenu> {
        self.menus.iter()
    }
}

/// Adds menus and entries to [`EditorMenus`] on an [`App`].
pub trait EditorMenuAppExt {
    /// Adds an empty menu titled `title` before the Help menu, if there is none with that title.
    fn add_editor_menu(&mut self, title: impl Into<String>) -> &mut Self;

    /// Adds `entry` as the last entry of the menu titled `menu`, adding the menu if needed.
    fn add_editor_menu_entry(
        &mut self,
        menu: impl Into<String>,
        entry: EditorMenuEntry,
    ) -> &mut Self;
}

impl EditorMenuAppExt for App {
    fn add_editor_menu(&mut self, title: impl Into<String>) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorMenus>()
            .menu_mut(title);
        self
    }

    fn add_editor_menu_entry(
        &mut self,
        menu: impl Into<String>,
        entry: EditorMenuEntry,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorMenus>()
            .menu_mut(menu)
            .push(entry);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
struct BuiltMenu {
    title: String,
    entries: Vec<BuiltEntry>,
}

#[derive(Clone, Debug, PartialEq)]
enum BuiltEntry {
    Item { label: String, run: RunAction },
    Separator,
}

/// The part of the menu bar that holds the menus of [`EditorMenus`] and the Panel menu.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct EditorMenuBar {
    built: Vec<(BuiltMenu, Entity)>,
}

/// Marker for the inspector's Panel menu, which the menu bar places after the Edit menu.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorPanelMenu;

/// Marker for a menu item built from an [`EditorMenuEntry`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorMenuItem;

fn built_menus(menus: &EditorMenus, actions: &EditorActions) -> Vec<BuiltMenu> {
    menus
        .iter()
        .filter(|menu| EditorMenus::is_standard(&menu.title) || !menu.entries.is_empty())
        .map(|menu| BuiltMenu {
            title: menu.title.clone(),
            entries: menu
                .entries
                .iter()
                .map(|entry| match entry {
                    EditorMenuEntry::Action { id, args, label } => BuiltEntry::Item {
                        label: label.clone().unwrap_or_else(|| {
                            actions
                                .get(id)
                                .map_or_else(|| id.clone().into_owned(), |info| info.label().into())
                        }),
                        run: RunAction::by_id(id.clone()).with_args(args.clone()),
                    },
                    EditorMenuEntry::Separator => BuiltEntry::Separator,
                })
                .collect(),
        })
        .collect()
}

pub(crate) fn build_menu_bar(
    menus: Res<EditorMenus>,
    actions: Res<EditorActions>,
    mut bars: Query<(Entity, &mut EditorMenuBar, &Children)>,
    panel_menus: Query<(), With<EditorPanelMenu>>,
    parents: Query<&ChildOf>,
    mut focus: Option<ResMut<InputFocus>>,
    mut commands: Commands,
) {
    let changed = menus.is_changed() || actions.is_changed();
    for (bar, mut bar_menus, children) in &mut bars {
        if !(changed || bar_menus.is_added()) {
            continue;
        }
        let wanted = built_menus(&menus, &actions);
        if bar_menus
            .built
            .iter()
            .map(|(menu, _)| menu)
            .eq(wanted.iter())
        {
            continue;
        }
        let mut stale = core::mem::take(&mut bar_menus.built);
        let mut built = Vec::with_capacity(wanted.len());
        for menu in wanted {
            let entity = match stale.iter().position(|(old, _)| *old == menu) {
                Some(index) => stale.remove(index).1,
                None => commands.spawn_scene(editor_menu(menu.clone())).id(),
            };
            built.push((menu, entity));
        }
        for (_, menu) in stale {
            if let Some(focus) = focus.as_mut()
                && focus.get().is_some_and(|focused| {
                    focused == menu || parents.iter_ancestors(focused).any(|e| e == menu)
                })
            {
                focus.clear();
            }
            commands.entity(menu).despawn();
        }
        let mut order: Vec<Entity> = built.iter().map(|(_, menu)| *menu).collect();
        if let Some(panel) = children
            .iter()
            .copied()
            .find(|&child| panel_menus.contains(child))
        {
            let after_edit = built
                .iter()
                .position(|(menu, _)| menu.title == EditorMenus::EDIT)
                .map_or(0, |index| index + 1);
            order.insert(after_edit, panel);
        }
        commands.entity(bar).replace_children(&order);
        bar_menus.built = built;
    }
}

fn editor_menu(menu: BuiltMenu) -> impl Scene {
    let title = menu.title;
    let disabled = if menu.entries.is_empty() {
        Some(bsn! { InteractionDisabled })
    } else {
        None
    };
    let entries: Vec<Box<dyn Scene>> = menu.entries.into_iter().map(menu_entry).collect();
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption(title) },
                @arrow: false,
            }
            @{disabled}
            ButtonVariant::Plain
            InheritableFont {
                font_size: size::COMPACT_FONT,
            }
            --
            @FeathersMenuPopup
            Children [ {entries} ]
        ]
    }
}

fn menu_entry(entry: BuiltEntry) -> Box<dyn Scene> {
    match entry {
        BuiltEntry::Item { label, run } => Box::new(bsn! {
            @FeathersMenuItem {
                @caption: bsn_list! { @caption(label) },
            }
            EditorMenuItem
            run
        }),
        BuiltEntry::Separator => Box::new(bsn! { @FeathersMenuDivider }),
    }
}
