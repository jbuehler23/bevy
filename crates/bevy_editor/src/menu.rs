use alloc::{boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    change_detection::DetectChanges,
    component::Component,
    component::Mutable,
    entity::Entity,
    hierarchy::{ChildOf, Children},
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
};
use bevy_feathers::{
    constants::size,
    controls::{ButtonVariant, FeathersMenu, FeathersMenuButton, FeathersMenuPopup},
    display::caption,
    font_styles::InheritableFont,
};
use bevy_input_focus::InputFocus;
use bevy_inspector::{operation_menu::operation_menu_scenes, panel_menu::panel_menu};
use bevy_operations::{
    args::OperationArgs,
    menu::{operation_menu_items, OperationMenuEntry, OperationMenuItem},
    registry::Operations,
};
use bevy_scene::prelude::*;
use bevy_ui::{px, InteractionDisabled, Node, UiRect, Val};

/// One entry of an [`EditorMenu`]: an item that runs an operation, a separator, or a submenu.
pub type EditorMenuEntry = OperationMenuEntry;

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

    /// Adds an entry in front of the one at `index`, or at the end of the menu if there are fewer.
    pub fn insert(&mut self, index: usize, entry: EditorMenuEntry) -> &mut Self {
        self.entries.insert(index.min(self.entries.len()), entry);
        self
    }

    /// Removes the entries that run the operation with `id`, and the separators that no longer separate
    /// anything. Submenus keep theirs. Returns whether there was one.
    pub fn remove_operation(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(
            |entry| !matches!(entry, EditorMenuEntry::Operation { id: known, .. } if known == id),
        );
        if self.entries.len() == before {
            return false;
        }
        let mut is_after_separator = true;
        self.entries.retain(|entry| {
            let is_separator = matches!(entry, EditorMenuEntry::Separator);
            !(core::mem::replace(&mut is_after_separator, is_separator) && is_separator)
        });
        self.entries
            .pop_if(|entry| matches!(entry, EditorMenuEntry::Separator));
        true
    }

    /// Changes the entries of the submenu titled `title`. If there is none, it is added in front of
    /// the entry at `index`. Without entries it is removed.
    pub fn set_submenu(
        &mut self,
        index: usize,
        title: &str,
        entries: Vec<EditorMenuEntry>,
    ) -> &mut Self {
        let known = self.entries.iter().position(
            |entry| matches!(entry, EditorMenuEntry::Submenu { title: known, .. } if known == title),
        );
        if let Some(known) = known {
            self.entries.remove(known);
        }
        if !entries.is_empty() {
            let entry = EditorMenuEntry::submenu(title, entries);
            self.insert(known.unwrap_or(index), entry);
        }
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

    fn position(&self, title: &str) -> Option<usize> {
        self.menus.iter().position(|menu| menu.title == title)
    }

    fn remove(&mut self, title: &str) -> bool {
        let before = self.menus.len();
        self.menus.retain(|menu| menu.title != title);
        self.menus.len() != before
    }

    fn move_to(&mut self, title: &str, index: usize) -> bool {
        let Some(from) = self.position(title) else {
            return false;
        };
        let menu = self.menus.remove(from);
        self.menus.insert(index.min(self.menus.len()), menu);
        true
    }
}

/// A set of menus shown in a row, such as the menu bar.
pub(crate) trait MenuSet: Resource {
    fn list(&self) -> &MenuList;
    fn is_standard(title: &str) -> bool;
    /// The scene of a menu that shows content of its own instead of entries.
    fn special_menu(_title: &str) -> Option<Box<dyn Scene>> {
        None
    }
}

/// The menus of the editor's menu bar, in the order they are shown.
///
/// It starts with the standard menus [`FILE`](Self::FILE), [`EDIT`](Self::EDIT),
/// [`DEBUG`](Self::DEBUG), [`PROJECT`](Self::PROJECT) and [`HELP`](Self::HELP), with the
/// inspector's Panel menu, [`PANEL`](Self::PANEL), after Edit. Other menus go before Help, or at
/// the end when there is no Help menu, in the order they are added. Any menu can be removed with
/// [`remove`](Self::remove) and moved with [`move_to`](Self::move_to); adding an entry to a
/// removed menu adds it again. The menu bar shows a standard menu with no entries as disabled and
/// leaves out any other menu with no entries. The Panel menu lists the inspector's panels and
/// shows no entries of its own. The menu bar is rebuilt when this or [`Operations`] changes.
#[derive(Resource, Debug)]
pub struct EditorMenus {
    list: MenuList,
}

impl Default for EditorMenus {
    fn default() -> Self {
        Self {
            list: MenuList::new(
                &[
                    Self::FILE,
                    Self::EDIT,
                    Self::PANEL,
                    Self::DEBUG,
                    Self::PROJECT,
                    Self::HELP,
                ],
                Some(Self::HELP),
            ),
        }
    }
}

impl EditorMenus {
    /// The title of the inspector's Panel menu.
    pub const PANEL: &'static str = "Panel";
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

    /// The index of the menu titled `title` in the order they are shown.
    pub fn position(&self, title: &str) -> Option<usize> {
        self.list.position(title)
    }

    /// Removes the menu titled `title` with its entries. Returns whether there was one.
    pub fn remove(&mut self, title: &str) -> bool {
        self.list.remove(title)
    }

    /// Moves the menu titled `title` to `index` in the order they are shown, or to the end when
    /// `index` is past it. Returns whether there was one.
    pub fn move_to(&mut self, title: &str, index: usize) -> bool {
        self.list.move_to(title, index)
    }
}

impl MenuSet for EditorMenus {
    fn list(&self) -> &MenuList {
        &self.list
    }

    fn is_standard(title: &str) -> bool {
        Self::is_standard(title)
    }

    fn special_menu(title: &str) -> Option<Box<dyn Scene>> {
        (title == Self::PANEL).then(|| -> Box<dyn Scene> {
            Box::new(bsn! {
                @panel_menu(ButtonVariant::Plain, false, size::SMALL_FONT)
                EditorPanelMenu
            })
        })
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

    /// Removes the menu titled `title` from [`EditorMenus`].
    fn remove_editor_menu(&mut self, title: &str) -> &mut Self;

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

    fn remove_editor_menu(&mut self, title: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorMenus>()
            .remove(title);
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
    entries: Vec<OperationMenuItem>,
    special: bool,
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

/// How the buttons in a [`MenuRow`] look.
pub(crate) struct MenuLook {
    variant: ButtonVariant,
    height: Val,
    padding: f32,
}

/// A row of menus built from a [`MenuSet`].
pub(crate) trait MenuRow: Component<Mutability = Mutable> {
    type Menus: MenuSet;
    const LOOK: MenuLook;
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)>;
}

impl MenuRow for EditorMenuBar {
    type Menus = EditorMenus;
    const LOOK: MenuLook = MenuLook {
        variant: ButtonVariant::Plain,
        height: size::ROW_HEIGHT,
        padding: 8.0,
    };
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)> {
        &mut self.built
    }
}

impl MenuRow for ScenePaneMenuBar {
    type Menus = ScenePaneMenus;
    const LOOK: MenuLook = MenuLook {
        variant: ButtonVariant::Normal,
        height: size::ICON_BUTTON,
        padding: 3.0,
    };
    fn built_mut(&mut self) -> &mut Vec<(BuiltMenu, Entity)> {
        &mut self.built
    }
}

/// Marker for the inspector's Panel menu in the menu bar.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorPanelMenu;

#[cfg(test)]
pub(crate) use bevy_inspector::operation_menu::OperationMenuItemNode as EditorMenuItem;

fn built_menus<M: MenuSet>(menus: &M, operations: &Operations) -> Vec<BuiltMenu> {
    menus
        .list()
        .menus
        .iter()
        .filter_map(|menu| {
            if M::special_menu(&menu.title).is_some() {
                return Some(BuiltMenu {
                    title: menu.title.clone(),
                    entries: Vec::new(),
                    special: true,
                });
            }
            (M::is_standard(&menu.title) || !menu.entries.is_empty()).then(|| BuiltMenu {
                title: menu.title.clone(),
                entries: operation_menu_items(&menu.entries, operations, &OperationArgs::new()),
                special: false,
            })
        })
        .collect()
}

pub(crate) fn build_menu_row<R: MenuRow>(
    menus: Res<R::Menus>,
    operations: Res<Operations>,
    mut bars: Query<(Entity, &mut R)>,
    parents: Query<&ChildOf>,
    mut focus: Option<ResMut<InputFocus>>,
    mut commands: Commands,
) {
    let changed = menus.is_changed() || operations.is_changed();
    for (bar, mut bar_menus) in &mut bars {
        if !(changed || bar_menus.is_added()) {
            continue;
        }
        let wanted = built_menus(&*menus, &operations);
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
                None => match R::Menus::special_menu(&menu.title) {
                    Some(scene) => commands.spawn_scene(scene).id(),
                    None => commands
                        .spawn_scene(editor_menu(menu.clone(), R::LOOK))
                        .id(),
                },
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
        let order: Vec<Entity> = built.iter().map(|(_, menu)| *menu).collect();
        commands.entity(bar).replace_children(&order);
        *bar_menus.built_mut() = built;
    }
}

fn editor_menu(menu: BuiltMenu, look: MenuLook) -> impl Scene {
    let MenuLook {
        variant,
        height,
        padding,
    } = look;
    let title = menu.title;
    let disabled = if menu.entries.is_empty() {
        Some(bsn! { InteractionDisabled })
    } else {
        None
    };
    let entries = operation_menu_scenes(menu.entries);
    bsn! {
        @FeathersMenu
        Node {
            height: {height},
            flex_shrink: 0.0,
        }
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption(title) },
                @arrow: false,
            }
            @{disabled}
            variant
            Node {
                height: {height},
                padding: {UiRect::horizontal(px(padding))},
            }
            InheritableFont {
                font_size: size::SMALL_FONT,
            }
            --
            @FeathersMenuPopup
            Children [ {entries} ]
        ]
    }
}
