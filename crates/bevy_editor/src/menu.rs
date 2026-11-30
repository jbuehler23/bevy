use alloc::{borrow::Cow, boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    component::Mutable,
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

#[derive(Debug)]
pub(crate) struct MenuList {
    menus: Vec<EditorMenu>,
    others_before: Option<&'static str>,
}

impl MenuList {
    fn new(standard: &[&'static str], others_before: Option<&'static str>) -> Self {
        Self {
            menus: standard
                .iter()
                .map(|title| EditorMenu {
                    title: (*title).into(),
                    entries: Vec::new(),
                })
                .collect(),
            others_before,
        }
    }

    fn menu_mut(&mut self, title: String) -> &mut EditorMenu {
        let index = match self.menus.iter().position(|menu| menu.title == title) {
            Some(index) => index,
            None => {
                let index = self
                    .others_before
                    .and_then(|before| self.menus.iter().position(|menu| menu.title == before))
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

    fn get(&self, title: &str) -> Option<&EditorMenu> {
        self.menus.iter().find(|menu| menu.title == title)
    }
}

/// A set of menus shown in a row, such as the menu bar.
pub(crate) trait MenuSet: Resource {
    fn list(&self) -> &MenuList;
    fn is_standard(title: &str) -> bool;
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
    list: MenuList,
}

impl Default for EditorMenus {
    fn default() -> Self {
        Self {
            list: MenuList::new(&Self::STANDARD, Some(Self::HELP)),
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
        self.list.menu_mut(title.into())
    }

    /// Returns the menu titled `title`.
    pub fn get(&self, title: &str) -> Option<&EditorMenu> {
        self.list.get(title)
    }

    /// Every menu, in the order they are shown.
    pub fn iter(&self) -> impl Iterator<Item = &EditorMenu> {
        self.list.menus.iter()
    }
}

impl MenuSet for EditorMenus {
    fn list(&self) -> &MenuList {
        &self.list
    }

    fn is_standard(title: &str) -> bool {
        Self::is_standard(title)
    }
}

/// The menus in the header of the scene pane, the center of the editor's dock where the app shows.
///
/// It always holds the standard menus [`VIEW`](Self::VIEW), [`SELECT`](Self::SELECT),
/// [`ADD`](Self::ADD) and [`ENTITY`](Self::ENTITY), in that order. Other menus go after them, in the
/// order they are added. The header shows a standard menu with no entries as disabled and leaves
/// out any other menu with no entries.
#[derive(Resource, Debug)]
pub struct ScenePaneMenus {
    list: MenuList,
}

impl Default for ScenePaneMenus {
    fn default() -> Self {
        Self {
            list: MenuList::new(&Self::STANDARD, None),
        }
    }
}

impl ScenePaneMenus {
    /// The title of the standard View menu.
    pub const VIEW: &'static str = "View";
    /// The title of the standard Select menu.
    pub const SELECT: &'static str = "Select";
    /// The title of the standard Add menu.
    pub const ADD: &'static str = "Add";
    /// The title of the standard Entity menu.
    pub const ENTITY: &'static str = "Entity";
    /// The titles of the standard menus, in the order they are shown.
    pub const STANDARD: [&'static str; 4] = [Self::VIEW, Self::SELECT, Self::ADD, Self::ENTITY];

    /// Whether `title` is the title of a standard menu.
    pub fn is_standard(title: &str) -> bool {
        Self::STANDARD.contains(&title)
    }

    /// Returns the menu titled `title`, adding an empty one at the end if there is none.
    pub fn menu_mut(&mut self, title: impl Into<String>) -> &mut EditorMenu {
        self.list.menu_mut(title.into())
    }

    /// Returns the menu titled `title`.
    pub fn get(&self, title: &str) -> Option<&EditorMenu> {
        self.list.get(title)
    }

    /// Every menu, in the order they are shown.
    pub fn iter(&self) -> impl Iterator<Item = &EditorMenu> {
        self.list.menus.iter()
    }
}

impl MenuSet for ScenePaneMenus {
    fn list(&self) -> &MenuList {
        &self.list
    }

    fn is_standard(title: &str) -> bool {
        Self::is_standard(title)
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

    /// Adds `entry` as the last entry of the scene pane menu titled `menu`, adding the menu if
    /// needed.
    fn add_scene_pane_menu_entry(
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

    fn add_scene_pane_menu_entry(
        &mut self,
        menu: impl Into<String>,
        entry: EditorMenuEntry,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ScenePaneMenus>()
            .menu_mut(menu)
            .push(entry);
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BuiltMenu {
    title: String,
    entries: Vec<BuiltEntry>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BuiltEntry {
    Item { label: String, run: RunAction },
    Separator,
}

/// The part of the menu bar that holds the menus of [`EditorMenus`] and the Panel menu.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct EditorMenuBar {
    built: Vec<(BuiltMenu, Entity)>,
}

/// The row in the scene pane header that holds the menus of [`ScenePaneMenus`].
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct ScenePaneMenuBar {
    built: Vec<(BuiltMenu, Entity)>,
}

/// A row of menus built from a [`MenuSet`].
pub(crate) trait MenuRow: Component<Mutability = Mutable> {
    type Menus: MenuSet;
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)>;
}

impl MenuRow for EditorMenuBar {
    type Menus = EditorMenus;
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)> {
        &mut self.built
    }
}

impl MenuRow for ScenePaneMenuBar {
    type Menus = ScenePaneMenus;
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)> {
        &mut self.built
    }
}

/// Marker for the inspector's Panel menu, which the menu bar places after the Edit menu.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorPanelMenu;

/// Marker for a menu item built from an [`EditorMenuEntry`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorMenuItem;

fn built_menus<M: MenuSet>(menus: &M, actions: &EditorActions) -> Vec<BuiltMenu> {
    menus
        .list()
        .menus
        .iter()
        .filter(|menu| M::is_standard(&menu.title) || !menu.entries.is_empty())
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

pub(crate) fn build_menu_row<R: MenuRow>(
    menus: Res<R::Menus>,
    actions: Res<EditorActions>,
    mut bars: Query<(Entity, &mut R, Option<&Children>)>,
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
        let wanted = built_menus(&*menus, &actions);
        if bar_menus
            .built_mut()
            .iter()
            .map(|(menu, _)| menu)
            .eq(wanted.iter())
        {
            continue;
        }
        let mut stale = core::mem::take(bar_menus.built_mut());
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
            .into_iter()
            .flatten()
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
        *bar_menus.built_mut() = built;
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
