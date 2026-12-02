//! The registry of inspector panels and the docks that show them.
//!
//! Every [presentation](crate::presentation) shows the panels in [`InspectorPanels`] in an
//! [`InspectorDock`]. [`InspectorDefaultPanelsPlugin`] registers the inspector's own panels there,
//! and an app or another crate adds one with
//! [`register_inspector_panel`](InspectorPanelAppExt::register_inspector_panel). A
//! panel registered while a dock exists is added as the last tab of the group that holds the
//! panels with the same [`InspectorPanelPlacement`], or in a new group if there is none. A panel
//! registered again has its open tab rebuilt with the new title and content.
//!
//! The Panel menu of [`panel_menu`] lists the registered panels and runs [`TogglePanel`] on them,
//! and after them [`ResetLayout`].
//! The [`OpenPanel`](crate::OpenPanel), [`ClosePanel`](crate::ClosePanel) and [`TogglePanel`] actions trigger [`OpenInspectorPanel`] and
//! [`CloseInspectorPanel`], which open and close panels in every dock. [`InspectorPanels`] keeps
//! which panels are closed, and a closed panel stays closed until it is opened again, even when it
//! is registered again.

use alloc::{boxed::Box, string::String, vec::Vec};

use bevy_app::{App, Plugin};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Ref},
    component::Component,
    entity::Entity,
    event::Event,
    hierarchy::Children,
    observer::On,
    query::{Added, Changed, Has, With},
    resource::Resource,
    system::{Commands, In, Query, Res, ResMut},
    template::template,
};
use bevy_editor_actions::{
    ActionArgs, ActionContextMenu, ActionMenuItem, ActionResult, ActionTooltipOptions,
    EditorAction, RunAction,
};
use bevy_feathers::{
    controls::{
        ButtonVariant, FeathersDock, FeathersMenu, FeathersMenuButton, FeathersMenuItemCheckbox,
        FeathersMenuPopup,
    },
    display::{caption, ThemedIcon},
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor},
    tokens,
};
use bevy_log::warn;
use bevy_math::Rect;
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::FontSize;
use bevy_ui::{px, widget::ImageNode, BackgroundColor, Checked, Display, Node, UiRect};
use bevy_ui_widgets::{
    dock_self_update, ControlOrientation, DockEdge, DockError, DockLeaf, DockNode, DockNodeBinding,
    DockNodeId, DockPanelContent, DockPanelTitle, DockTabBinding, DockTree, SplitPane, TabList,
};

use crate::{
    action_menu::action_menu_scenes,
    actions::{ResetLayout, TogglePanel, PANEL_CONTEXT},
    archetype_list::archetype_list_body,
    details_panel::details_body,
    entity_tree::entity_tree_body,
    icons,
    observer_list::observer_list_body,
    pane_header::CenterHeaderRow,
    resource_list::resource_list_body,
    schedule_list::schedule_list_body,
};

/// Marker for a dock that shows the panels in [`InspectorPanels`].
///
/// Its tabs follow the open and closed state of the panels, their content is built from the
/// registry, and the group that holds no tabs is see-through. Spawn one with [`inspector_dock`].
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InspectorDock;

/// The group of an [`InspectorDock`] a panel joins when the dock is first built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InspectorPanelPlacement {
    /// The group left of the app.
    Left,
    /// The group right of the app.
    Right,
    /// A group below the app, created only when a panel is placed there.
    Bottom,
}

impl InspectorPanelPlacement {
    /// The placement named `"left"`, `"right"` or `"bottom"`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    /// The name of the placement: `"left"`, `"right"` or `"bottom"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }

    fn share_of_center(self) -> f32 {
        match self {
            InspectorPanelPlacement::Left | InspectorPanelPlacement::Bottom => 1.0 / 3.0,
            InspectorPanelPlacement::Right => 1.3 / 3.0,
        }
    }
}

type SceneFn = Box<dyn Fn() -> Box<dyn Scene> + Send + Sync>;

/// A panel the inspector shows as a dock tab.
pub struct InspectorPanel {
    title: String,
    placement: InspectorPanelPlacement,
    scene: SceneFn,
    header: Option<SceneFn>,
    icon: Option<String>,
    floating_rect: Option<Rect>,
}

impl InspectorPanel {
    /// Creates a panel whose content is built by `scene` each time its tab is built.
    pub fn new<S: Scene>(
        title: impl Into<String>,
        placement: InspectorPanelPlacement,
        scene: impl Fn() -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            placement,
            scene: Box::new(move || -> Box<dyn Scene> { Box::new(scene()) }),
            header: None,
            icon: None,
            floating_rect: None,
        }
    }

    /// Adds controls built by `header`, which the pane header shows while the panel's tab is
    /// active.
    pub fn with_header<S: Scene>(mut self, header: impl Fn() -> S + Send + Sync + 'static) -> Self {
        self.header = Some(Box::new(move || -> Box<dyn Scene> { Box::new(header()) }));
        self
    }

    /// Sets the asset path of the icon the pane selector and the panel lists show for the panel.
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Sets the rectangle the panel's box starts at in the floating presentation, in logical pixels
    /// from the top left of the inspector. Without one, its placement decides where it goes.
    pub fn with_floating_rect(mut self, rect: Rect) -> Self {
        self.floating_rect = Some(rect);
        self
    }

    /// The rectangle the panel's box starts at in the floating presentation, if one was set.
    pub fn floating_rect(&self) -> Option<Rect> {
        self.floating_rect
    }

    /// The asset path of the panel's icon, if it has one.
    pub fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    /// The title shown on the panel's tab.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The group the panel joins when a dock is first built.
    pub fn placement(&self) -> InspectorPanelPlacement {
        self.placement
    }

    /// Builds the panel's content, which is spawned as the only child of the tab's content.
    pub fn scene(&self) -> Box<dyn Scene> {
        (self.scene)()
    }

    /// Builds the panel's header controls, if it has any.
    pub fn header_scene(&self) -> Option<Box<dyn Scene>> {
        self.header.as_ref().map(|header| header())
    }

    pub(crate) fn has_header(&self) -> bool {
        self.header.is_some()
    }
}

pub(crate) struct RegisteredPanel {
    key: String,
    pub(crate) panel: InspectorPanel,
    pub(crate) revision: u64,
}

impl InspectorPanel {
    /// The inspector's entity tree, placed on the left.
    pub fn entities() -> Self {
        Self::new("Entities", InspectorPanelPlacement::Left, entity_tree_body)
            .with_icon(icons::ENTITIES_PANEL)
    }

    /// The inspector's list of the world's resources, placed on the left.
    pub fn resources() -> Self {
        Self::new(
            "Resources",
            InspectorPanelPlacement::Left,
            resource_list_body,
        )
        .with_icon(icons::RESOURCES_PANEL)
    }

    /// The inspector's list of the world's observers, placed at the bottom. It has no icon.
    pub fn observers() -> Self {
        Self::new(
            "Observers",
            InspectorPanelPlacement::Bottom,
            observer_list_body,
        )
    }

    /// The inspector's list of the world's archetypes, placed at the bottom. It has no icon.
    pub fn archetypes() -> Self {
        Self::new(
            "Archetypes",
            InspectorPanelPlacement::Bottom,
            archetype_list_body,
        )
    }

    /// The inspector's tree of the world's schedules and their systems, placed at the bottom. It
    /// has no icon.
    pub fn schedules() -> Self {
        Self::new(
            "Schedules",
            InspectorPanelPlacement::Bottom,
            schedule_list_body,
        )
    }

    /// The inspector's details of the selected entity, placed on the right.
    pub fn details() -> Self {
        Self::new("Details", InspectorPanelPlacement::Right, details_body)
            .with_icon(icons::DETAILS_PANEL)
    }
}

/// Registers the inspector's own panels: [`InspectorPanel::entities`],
/// [`InspectorPanel::resources`] and [`InspectorPanel::details`] under
/// [`InspectorPanels::ENTITIES`], [`InspectorPanels::RESOURCES`] and [`InspectorPanels::DETAILS`].
///
/// It is part of `DefaultPlugins` with the `inspector` cargo feature. An app that wants other
/// panels disables it and registers its own, or some of these, with
/// [`register_inspector_panel`](InspectorPanelAppExt::register_inspector_panel).
#[derive(Default)]
pub struct InspectorDefaultPanelsPlugin;

impl Plugin for InspectorDefaultPanelsPlugin {
    fn build(&self, app: &mut App) {
        app.register_inspector_panel(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register_inspector_panel(InspectorPanels::RESOURCES, InspectorPanel::resources())
            .register_inspector_panel(InspectorPanels::DETAILS, InspectorPanel::details());
    }
}

/// The panels of the inspector by dock panel key, in registration order.
///
/// It starts empty. Registration order is the order of tabs in a group. It also keeps the keys of
/// closed panels, which every dock leaves out.
#[derive(Resource, Default)]
pub struct InspectorPanels {
    panels: Vec<RegisteredPanel>,
    next_revision: u64,
    pub(crate) closed: Vec<String>,
}

impl InspectorPanels {
    /// The key of the entity tree panel.
    pub const ENTITIES: &'static str = "inspector.entities";
    /// The key of the resource list panel.
    pub const RESOURCES: &'static str = "inspector.resources";
    /// The key of the details panel.
    pub const DETAILS: &'static str = "inspector.details";
    /// The key of the observer list panel, which
    /// [`InspectorObserversPlugin`](crate::observer_list::InspectorObserversPlugin) registers.
    pub const OBSERVERS: &'static str = "inspector.observers";
    /// The key of the archetype list panel, which
    /// [`InspectorArchetypesPlugin`](crate::archetype_list::InspectorArchetypesPlugin) registers.
    pub const ARCHETYPES: &'static str = "inspector.archetypes";
    /// The key of the schedule list panel, which
    /// [`InspectorSchedulesPlugin`](crate::schedule_list::InspectorSchedulesPlugin) registers.
    pub const SCHEDULES: &'static str = "inspector.schedules";

    /// Registers a panel under `key`. A panel registered again replaces its title and content in
    /// open tabs, which stay where they are when the placement changes.
    pub fn register(&mut self, key: impl Into<String>, panel: InspectorPanel) -> &mut Self {
        let key = key.into();
        let revision = self.next_revision;
        self.next_revision += 1;
        match self
            .panels
            .iter_mut()
            .find(|registered| registered.key == key)
        {
            Some(registered) => {
                registered.panel = panel;
                registered.revision = revision;
            }
            None => self.panels.push(RegisteredPanel {
                key,
                panel,
                revision,
            }),
        }
        self
    }

    /// Returns the panel registered under `key`.
    pub fn get(&self, key: &str) -> Option<&InspectorPanel> {
        self.registered(key).map(|registered| &registered.panel)
    }

    /// Every registered panel with its key, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &InspectorPanel)> {
        self.panels
            .iter()
            .map(|registered| (registered.key.as_str(), &registered.panel))
    }

    /// Returns true if a panel is registered under `key` and has not been closed with
    /// [`CloseInspectorPanel`].
    pub fn is_open(&self, key: &str) -> bool {
        self.registered(key).is_some() && !self.is_closed(key)
    }

    pub(crate) fn is_closed(&self, key: &str) -> bool {
        self.closed.iter().any(|closed| closed == key)
    }

    pub(crate) fn registered(&self, key: &str) -> Option<&RegisteredPanel> {
        self.panels.iter().find(|registered| registered.key == key)
    }
}

/// Registers inspector panels on an [`App`].
pub trait InspectorPanelAppExt {
    /// Registers a panel in [`InspectorPanels`], whether or not
    /// [`InspectorPlugin`](crate::InspectorPlugin) has been added.
    fn register_inspector_panel(
        &mut self,
        key: impl Into<String>,
        panel: InspectorPanel,
    ) -> &mut Self;
}

impl InspectorPanelAppExt for App {
    fn register_inspector_panel(
        &mut self,
        key: impl Into<String>,
        panel: InspectorPanel,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<InspectorPanels>()
            .register(key, panel);
        self
    }
}

/// Opens the panel under `key` in every [`InspectorDock`] and makes it the active tab of its group.
///
/// A closed panel joins its [`InspectorPanelPlacement`] group as a new tab, and a closed key with
/// no registration joins the bottom group. With a [`group`](Self::group), the dock of that group
/// shows the panel there instead, moving its tab from another group if needed. It also marks the
/// panel open in [`InspectorPanels`], so a dock spawned later is built with it. A hidden dock
/// changes right away.
#[derive(Event, Clone, Debug)]
pub struct OpenInspectorPanel {
    /// The key the panel is registered under.
    pub key: String,
    /// A group entity of an [`InspectorDock`], one with a [`DockNodeBinding`], to show the panel
    /// in. Any other entity is ignored.
    pub group: Option<Entity>,
}

impl OpenInspectorPanel {
    /// Creates the event for the panel under `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            group: None,
        }
    }

    /// Shows the panel in `group` of its dock.
    pub fn in_group(mut self, group: Entity) -> Self {
        self.group = Some(group);
        self
    }
}

/// Closes the panel under `key` in every [`InspectorDock`]. It stays closed until it is opened
/// again, even if it is registered again.
///
/// It also marks the panel closed in [`InspectorPanels`], so a dock spawned later is built without
/// it. A hidden dock loses the tab right away.
#[derive(Event, Clone, Debug)]
pub struct CloseInspectorPanel {
    /// The key the panel is registered under.
    pub key: String,
}

impl CloseInspectorPanel {
    /// Creates the event for the panel under `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self { key: key.into() }
    }
}

#[derive(Component, Clone, Default)]
pub(crate) struct PanelMenu {
    entries: Vec<PanelEntry>,
}

#[derive(Component, Clone, Default)]
pub(crate) struct PanelMenuItem(pub(crate) String);

#[derive(Component, Clone)]
pub(crate) struct SeeThroughGroup {
    background: Option<ThemeBackgroundColor>,
    strip_display: Display,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BuiltPanel(Option<u64>);

pub(crate) fn build_inspector_panels(
    contents: Query<(Entity, Ref<DockPanelContent>, Option<&BuiltPanel>)>,
    docks: Query<(), With<InspectorDock>>,
    panels: Res<InspectorPanels>,
    mut commands: Commands,
) {
    for (content, panel, built) in &contents {
        if !(panel.is_added() || panels.is_changed()) || !docks.contains(panel.dock) {
            continue;
        }
        let key = panel.panel.as_str();
        if build_panel_body(&mut commands, content, key, &panels, built) {
            let title = panels.get(key).map_or(key, InspectorPanel::title);
            commands.entity(content).insert(DockPanelTitle::new(title));
        }
    }
}

/// The registration of the panel under `key` that content built now is built from.
pub(crate) fn panel_revision(panels: &InspectorPanels, key: &str) -> BuiltPanel {
    BuiltPanel(panels.registered(key).map(|registered| registered.revision))
}

/// Builds the content of the panel under `key` from its registration as the only child of
/// `content`, unless `built` is the registration it was last built from. Returns whether it built.
///
/// A key with no registration leaves `content` empty.
pub(crate) fn build_panel_body(
    commands: &mut Commands,
    content: Entity,
    key: &str,
    panels: &InspectorPanels,
    built: Option<&BuiltPanel>,
) -> bool {
    let registered = panels.registered(key);
    let revision = panel_revision(panels, key);
    if built == Some(&revision) {
        return false;
    }
    let mut content = commands.entity(content);
    if built.is_some() {
        content.despawn_related::<Children>();
    }
    content.insert(revision);
    if let Some(registered) = registered {
        let body = registered.panel.scene();
        content.apply_scene(bsn! {
            Children [
                @{body}
                Node { flex_grow: 1.0, min_width: px(0) }
            ]
        });
    }
    true
}

pub(crate) fn follow_inspector_panels(
    panels: Res<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<InspectorDock>>,
) -> bevy_ecs::error::Result {
    for mut tree in &mut docks {
        follow_panels(&panels, &mut tree)?;
    }
    Ok(())
}

/// Removes the tabs of closed panels from `tree` and adds the open panels it lacks.
pub(crate) fn follow_panels(
    panels: &InspectorPanels,
    tree: &mut DockTree,
) -> Result<(), DockError> {
    for key in &panels.closed {
        remove_tabs(tree, key)?;
    }
    let Some(center) = center_group(tree) else {
        return Ok(());
    };
    for (key, panel) in panels.iter() {
        if !panels.is_closed(key) && tree.find_panel(key).is_none() {
            add_panel(tree, panels, center, key, panel.placement())?;
        }
    }
    Ok(())
}

pub(crate) fn center_group(tree: &DockTree) -> Option<DockNodeId> {
    tree.leaves()
        .find(|(_, leaf)| leaf.is_persistent())
        .map(|(leaf, _)| leaf)
}

fn remove_tabs(tree: &mut DockTree, key: &str) -> Result<(), DockError> {
    while let Some((_, tab)) = tree.find_panel(key) {
        tree.remove_tab(tab)?;
    }
    Ok(())
}

pub(crate) fn open_inspector_panel(
    open: On<OpenInspectorPanel>,
    mut panels: ResMut<InspectorPanels>,
    mut docks: Query<(Entity, &mut DockTree), With<InspectorDock>>,
    groups: Query<&DockNodeBinding>,
) -> bevy_ecs::error::Result {
    let key = open.key.as_str();
    let target = open.group.and_then(|group| groups.get(group).ok()).copied();
    let was_closed = panels.is_closed(key);
    if was_closed {
        panels.closed.retain(|closed| closed != key);
    }
    let placement = panels
        .get(key)
        .map(InspectorPanel::placement)
        .or(was_closed.then_some(InspectorPanelPlacement::Bottom));
    for (dock, mut tree) in &mut docks {
        if let Some(target) =
            target.filter(|target| target.dock == dock && tree.leaf(target.node).is_some())
        {
            match tree.find_panel(key) {
                Some((leaf, tab)) if leaf != target.node => {
                    tree.move_tab(tab, target.node, None)?;
                }
                Some((leaf, tab)) => {
                    tree.set_active(leaf, tab)?;
                }
                None if placement.is_some() => {
                    tree.add_tab(target.node, key)?;
                }
                None => {}
            }
            continue;
        }
        if tree.find_panel(key).is_none() {
            let (Some(placement), Some(center)) = (placement, center_group(&tree)) else {
                continue;
            };
            add_panel(&mut tree, &panels, center, key, placement)?;
        }
        if let Some((leaf, tab)) = tree.find_panel(key) {
            tree.set_active(leaf, tab)?;
        }
    }
    Ok(())
}

pub(crate) fn close_inspector_panel(
    close: On<CloseInspectorPanel>,
    mut panels: ResMut<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<InspectorDock>>,
) -> bevy_ecs::error::Result {
    let key = close.key.as_str();
    if !panels.is_closed(key) {
        panels.closed.push(key.into());
    }
    for mut tree in &mut docks {
        remove_tabs(&mut tree, key)?;
    }
    Ok(())
}

pub(crate) fn open_panel(In(args): In<ActionArgs>, mut commands: Commands) -> ActionResult {
    let Some(key) = args.get_str("key") else {
        return ActionResult::Canceled;
    };
    let mut open = OpenInspectorPanel::new(key);
    open.group = args.get_entity("group");
    commands.trigger(open);
    ActionResult::Finished
}

const NO_DOCK: &str = "Not available without a dock";
const PANE_GONE: &str = "The pane no longer exists";

/// Why [`open_panel`] cannot show the panel in the group of the `group` argument, or `None` when
/// it can: always without a `group` argument, and with one only when it is a group of an
/// [`InspectorDock`].
fn open_panel_blocker(
    args: &ActionArgs,
    docks: &Query<&DockTree, With<InspectorDock>>,
    groups: &Query<&DockNodeBinding>,
) -> Option<&'static str> {
    let group = args.get_entity("group")?;
    let Ok(binding) = groups.get(group) else {
        return Some(if docks.is_empty() { NO_DOCK } else { PANE_GONE });
    };
    match docks.get(binding.dock) {
        Ok(tree) if tree.leaf(binding.node).is_some() => None,
        Ok(_) => Some(PANE_GONE),
        Err(_) => Some("Not a pane of the inspector"),
    }
}

/// Whether [`open_panel`] can show the panel, see [`open_panel_blocker`].
pub(crate) fn open_panel_available(
    In(args): In<ActionArgs>,
    docks: Query<&DockTree, With<InspectorDock>>,
    groups: Query<&DockNodeBinding>,
) -> bool {
    open_panel_blocker(&args, &docks, &groups).is_none()
}

/// Why [`open_panel`] cannot show the panel in the group of the `group` argument.
pub(crate) fn open_panel_unavailable_reason(
    In(args): In<ActionArgs>,
    docks: Query<&DockTree, With<InspectorDock>>,
    groups: Query<&DockNodeBinding>,
) -> Option<String> {
    open_panel_blocker(&args, &docks, &groups).map(Into::into)
}

pub(crate) fn close_panel(In(args): In<ActionArgs>, mut commands: Commands) -> ActionResult {
    let Some(key) = args.get_str("key") else {
        return ActionResult::Canceled;
    };
    commands.trigger(CloseInspectorPanel::new(key));
    ActionResult::Finished
}

pub(crate) fn toggle_panel(
    In(args): In<ActionArgs>,
    panels: Res<InspectorPanels>,
    mut commands: Commands,
) -> ActionResult {
    let Some(key) = args.get_str("key") else {
        return ActionResult::Canceled;
    };
    if panels.is_closed(key) {
        commands.trigger(OpenInspectorPanel::new(key));
    } else {
        commands.trigger(CloseInspectorPanel::new(key));
    }
    ActionResult::Finished
}

/// A panel as a menu lists it: its key, title and icon.
pub(crate) type PanelEntry = (String, String, Option<String>);

/// Whether a menu listing `entries` shows an icon slot before every title.
pub(crate) fn any_icon(entries: &[PanelEntry]) -> bool {
    entries.iter().any(|(.., icon)| icon.is_some())
}

fn panel_menu_entries<'a>(
    panels: &InspectorPanels,
    trees: impl Iterator<Item = &'a DockTree>,
) -> Vec<PanelEntry> {
    let mut unregistered: Vec<String> = trees
        .flat_map(|tree| tree.tabs().map(|(_, tab)| tab.panel.as_str().to_owned()))
        .chain(panels.closed.iter().cloned())
        .filter(|key| panels.get(key).is_none())
        .collect();
    unregistered.sort_unstable();
    unregistered.dedup();
    panels
        .iter()
        .map(|(key, panel)| {
            (
                key.to_owned(),
                panel.title().to_owned(),
                panel.icon().map(String::from),
            )
        })
        .chain(unregistered.into_iter().map(|key| (key.clone(), key, None)))
        .collect()
}

pub(crate) fn build_panel_menu(
    panels: Res<InspectorPanels>,
    docks: Query<Ref<DockTree>, With<InspectorDock>>,
    mut menus: Query<(Entity, &mut PanelMenu)>,
    mut commands: Commands,
) {
    let changed = panels.is_changed() || docks.iter().any(|tree| tree.is_changed());
    for (menu, mut built) in &mut menus {
        if !(changed || built.is_added()) {
            continue;
        }
        let entries = panel_menu_entries(&panels, docks.iter().map(Ref::into_inner));
        if built.entries == entries {
            continue;
        }
        let reserve = any_icon(&entries);
        let mut items: Vec<Box<dyn Scene>> = entries
            .iter()
            .map(|(key, title, icon)| -> Box<dyn Scene> {
                Box::new(panel_menu_item(
                    key.clone(),
                    title.clone(),
                    menu_icon(icon.clone(), reserve),
                ))
            })
            .collect();
        if !entries.is_empty() {
            items.extend(action_menu_scenes(alloc::vec![
                ActionMenuItem::Separator,
                ActionMenuItem::Action {
                    label: ResetLayout::LABEL.into(),
                    run: RunAction::new::<ResetLayout>(),
                },
            ]));
        }
        built.entries = entries;
        commands
            .entity(menu)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
}

pub(crate) fn sync_panel_menu(
    panels: Res<InspectorPanels>,
    added: Query<(), Added<PanelMenuItem>>,
    items: Query<(Entity, &PanelMenuItem, Has<Checked>)>,
    mut commands: Commands,
) {
    if !panels.is_changed() && added.is_empty() {
        return;
    }
    for (item, PanelMenuItem(key), checked) in &items {
        set_checked(&mut commands, item, checked, !panels.is_closed(key));
    }
}

pub(crate) fn set_checked(commands: &mut Commands, item: Entity, checked: bool, want: bool) {
    match (want, checked) {
        (true, false) => {
            commands.entity(item).insert(Checked);
        }
        (false, true) => {
            commands.entity(item).remove::<Checked>();
        }
        _ => {}
    }
}

fn panel_menu_item(key: String, title: String, icon: impl Scene) -> impl Scene {
    let toggle = RunAction::new::<TogglePanel>().with_args(TogglePanel::args(key.clone()));
    check_menu_item(title, icon, PanelMenuItem(key), toggle)
}

/// The size of a panel icon in a menu, in logical pixels.
const MENU_ICON_SIZE: f32 = 16.0;

/// Marker for the slot before the title of a menu entry that names a panel, which shows the
/// panel's icon.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PanelMenuIcon;

/// The slot before the title of a menu entry, showing `icon`. Without `reserve` it takes no space,
/// for menus where no entry has an icon.
pub(crate) fn menu_icon(icon: Option<String>, reserve: bool) -> impl Scene {
    let display = if reserve {
        Display::Flex
    } else {
        Display::None
    };
    let image = icon.map(|icon| {
        bsn! {
            ImageNode { image: {icon.clone()} }
            ThemedIcon
        }
    });
    bsn! {
        PanelMenuIcon
        Node {
            display: {display},
            width: px(MENU_ICON_SIZE),
            height: px(MENU_ICON_SIZE),
            flex_shrink: 0.0,
            margin: UiRect::right(px(6)),
        }
        Pickable::IGNORE
        @{image}
    }
}

/// A menu item with a check mark, which `item` marks and `run` runs. The `icon` scene goes
/// between the check mark and the title.
pub(crate) fn check_menu_item<I, S>(title: String, icon: S, item: I, run: RunAction) -> impl Scene
where
    I: Component + Clone + Unpin,
    S: Scene,
{
    let tooltip = ActionTooltipOptions::MENU_ITEM;
    bsn! {
        @FeathersMenuItemCheckbox {
            @caption: bsn_list! {
                @{icon}
                --
                @caption(title)
            }
        }
        item
        run
        tooltip
    }
}

pub(crate) fn see_through_empty_groups(
    docks: Query<(Entity, &DockTree), (With<InspectorDock>, Changed<DockTree>)>,
    groups: Query<(
        Entity,
        &DockNodeBinding,
        Has<SplitPane>,
        Option<&Children>,
        Option<&ThemeBackgroundColor>,
        Option<&SeeThroughGroup>,
    )>,
    tab_lists: Query<(), With<TabList>>,
    center_headers: Query<(), With<CenterHeaderRow>>,
    pickables: Query<&Pickable>,
    mut nodes: Query<&mut Node>,
    mut commands: Commands,
) {
    for (dock, tree) in &docks {
        for (group, binding, is_split, children, background, saved) in &groups {
            if binding.dock != dock {
                continue;
            }
            if is_split {
                if pickables.get(group) != Ok(&Pickable::IGNORE) {
                    commands.entity(group).insert(Pickable::IGNORE);
                }
                continue;
            }
            let empty = tree
                .leaf(binding.node)
                .is_some_and(|leaf| leaf.tabs().is_empty());
            if empty == saved.is_some() {
                continue;
            }
            let mut strip_display = Display::None;
            for &child in children.iter().flat_map(|children| children.iter()) {
                if center_headers.contains(child) {
                    continue;
                }
                if !tab_lists.contains(child) {
                    pass_pointer(&mut commands, child, empty);
                } else if let Ok(mut node) = nodes.get_mut(child) {
                    let display = saved.map_or(Display::None, |saved| saved.strip_display);
                    strip_display = core::mem::replace(&mut node.display, display);
                }
            }
            pass_pointer(&mut commands, group, empty);
            let mut group = commands.entity(group);
            match saved {
                None => {
                    group
                        .remove::<(ThemeBackgroundColor, BackgroundColor)>()
                        .insert(SeeThroughGroup {
                            background: background.cloned(),
                            strip_display,
                        });
                }
                Some(saved) => {
                    group.remove::<SeeThroughGroup>();
                    if let Some(background) = saved.background.clone() {
                        group.insert(background);
                    }
                }
            }
        }
    }
}

fn pass_pointer(commands: &mut Commands, entity: Entity, pass: bool) {
    if pass {
        commands.entity(entity).insert(Pickable::IGNORE);
    } else {
        commands.entity(entity).remove::<Pickable>();
    }
}

fn add_panel(
    tree: &mut DockTree,
    panels: &InspectorPanels,
    center: DockNodeId,
    key: &str,
    placement: InspectorPanelPlacement,
) -> Result<(), DockError> {
    if let Some(group) = placement_group(tree, panels, placement, None) {
        let active = tree.leaf(group).and_then(DockLeaf::active);
        tree.add_tab(group, key)?;
        if let Some(active) = active {
            tree.set_active(group, active)?;
        }
        return Ok(());
    }
    let (target, edge) = placement_edge(tree, center, placement);
    let (group, _) = tree.split(target, edge, key)?;
    size_new_group(tree, group, center, placement);
    Ok(())
}

/// The group for panels registered with `placement`, leaving out the panel under `except`: a group
/// on that side of the app whose tabs are mostly of that placement.
fn placement_group(
    tree: &DockTree,
    panels: &InspectorPanels,
    placement: InspectorPanelPlacement,
    except: Option<&str>,
) -> Option<DockNodeId> {
    let center = center_group(tree)?;
    tree.leaves()
        .filter(|(leaf, _)| *leaf != center)
        .find(|(leaf, group)| {
            let (mut same, mut other) = (0, 0);
            for tab in group.tabs() {
                if except == Some(tab.panel.as_str()) {
                    continue;
                }
                match panels
                    .get(tab.panel.as_str())
                    .map(InspectorPanel::placement)
                {
                    Some(registered) if registered == placement => same += 1,
                    Some(_) => other += 1,
                    None => {}
                }
            }
            same > other && side_of(tree, *leaf, center) == Some(placement)
        })
        .map(|(leaf, _)| leaf)
}

fn side_of(
    tree: &DockTree,
    leaf: DockNodeId,
    center: DockNodeId,
) -> Option<InspectorPanelPlacement> {
    let path = |mut node: DockNodeId| {
        let mut path = alloc::vec![node];
        while let Some(parent) = tree.parent_of(node) {
            path.push(parent);
            node = parent;
        }
        path
    };
    let (leaf_path, center_path) = (path(leaf), path(center));
    let shared = leaf_path
        .iter()
        .position(|node| center_path.contains(node))
        .filter(|index| *index > 0)?;
    let center_index = center_path
        .iter()
        .position(|node| *node == leaf_path[shared])
        .filter(|index| *index > 0)?;
    let split = tree.node(leaf_path[shared]).and_then(DockNode::as_split)?;
    let position = |node| split.children().iter().position(|child| child.node == node);
    let before = position(leaf_path[shared - 1])? < position(center_path[center_index - 1])?;
    match (split.orientation(), before) {
        (ControlOrientation::Horizontal, true) => Some(InspectorPanelPlacement::Left),
        (ControlOrientation::Horizontal, false) => Some(InspectorPanelPlacement::Right),
        (ControlOrientation::Vertical, false) => Some(InspectorPanelPlacement::Bottom),
        (ControlOrientation::Vertical, true) => None,
    }
}

/// Where a new group for `placement` goes: the edge of the dock beside the app, or below it.
fn placement_edge(
    tree: &DockTree,
    center: DockNodeId,
    placement: InspectorPanelPlacement,
) -> (DockNodeId, DockEdge) {
    match placement {
        InspectorPanelPlacement::Left => (tree.root(), DockEdge::Left),
        InspectorPanelPlacement::Right => (tree.root(), DockEdge::Right),
        InspectorPanelPlacement::Bottom => (center, DockEdge::Bottom),
    }
}

fn size_new_group(
    tree: &mut DockTree,
    group: DockNodeId,
    center: DockNodeId,
    placement: InspectorPanelPlacement,
) {
    if let Some((split, sizes)) = new_group_sizes(tree, group, center, placement) {
        tree.set_sizes(split, &sizes).ok();
    }
}

/// Moves the tab of the panel under `key` to the group of `placement`, chosen as for a panel
/// registered there, and makes it active. Returns whether it moved.
pub(crate) fn move_panel_tab(
    tree: &mut DockTree,
    panels: &InspectorPanels,
    key: &str,
    placement: InspectorPanelPlacement,
) -> Result<bool, DockError> {
    let (Some((leaf, tab)), Some(center)) = (tree.find_panel(key), center_group(tree)) else {
        return Ok(false);
    };
    match placement_group(tree, panels, placement, Some(key)) {
        Some(group) if group == leaf => Ok(false),
        Some(group) => {
            tree.move_tab(tab, group, None)?;
            Ok(true)
        }
        None => {
            let alone = tree.leaf(leaf).is_some_and(|leaf| leaf.tabs().len() == 1);
            let (target, edge) = placement_edge(tree, center, placement);
            if alone && at_edge(tree, leaf, target, edge) {
                return Ok(false);
            }
            let group = tree.move_tab_to_edge(tab, target, edge)?;
            size_new_group(tree, group, center, placement);
            Ok(true)
        }
    }
}

/// Whether `leaf` is where a split of `target` at `edge` would put a new group.
fn at_edge(tree: &DockTree, leaf: DockNodeId, target: DockNodeId, edge: DockEdge) -> bool {
    let Some(parent) = tree.parent_of(leaf) else {
        return false;
    };
    let Some(split) = tree.node(parent).and_then(DockNode::as_split) else {
        return false;
    };
    if split.orientation() != edge.orientation() {
        return false;
    }
    let position = |node| split.children().iter().position(|child| child.node == node);
    let Some(index) = position(leaf) else {
        return false;
    };
    if parent == target {
        return match edge.is_start() {
            true => index == 0,
            false => index + 1 == split.children().len(),
        };
    }
    position(target).is_some_and(|target| match edge.is_start() {
        true => index + 1 == target,
        false => index == target + 1,
    })
}

/// Moves the open panel under the `key` argument to the group of the `placement` argument,
/// `"left"`, `"right"` or `"bottom"`, in every [`InspectorDock`]. Canceled when it moved nowhere.
pub(crate) fn move_panel(
    In(args): In<ActionArgs>,
    panels: Res<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<InspectorDock>>,
) -> ActionResult {
    let (Some(key), Some(placement)) = (
        args.get_str("key"),
        args.get_str("placement")
            .and_then(InspectorPanelPlacement::from_name),
    ) else {
        return ActionResult::Canceled;
    };
    let mut moved = false;
    for mut tree in &mut docks {
        let mut moved_tree = tree.bypass_change_detection().clone();
        match move_panel_tab(&mut moved_tree, &panels, key, placement) {
            Ok(true) => {
                *tree = moved_tree;
                moved = true;
            }
            Ok(false) => {}
            Err(error) => warn!("failed to move inspector panel `{key}`: {error}"),
        }
    }
    if moved {
        ActionResult::Finished
    } else {
        ActionResult::Canceled
    }
}

/// Whether [`move_panel`] would move the open panel under the `key` argument.
/// Why [`move_panel`] cannot move the panel of the `key` argument to the `placement` argument,
/// or `None` when it can.
fn move_panel_blocker(
    args: &ActionArgs,
    panels: &InspectorPanels,
    docks: &Query<&DockTree, With<InspectorDock>>,
) -> Option<&'static str> {
    let Some(key) = args.get_str("key") else {
        return Some("No panel given");
    };
    let Some(placement) = args
        .get_str("placement")
        .and_then(InspectorPanelPlacement::from_name)
    else {
        return Some("Unknown placement");
    };
    if docks.is_empty() {
        return Some(NO_DOCK);
    }
    let mut blocker = "The panel is closed";
    for tree in docks {
        if tree.find_panel(key).is_none() {
            continue;
        }
        if center_group(tree).is_none() {
            blocker = "The dock has no center pane";
            continue;
        }
        match move_panel_tab(&mut tree.clone(), panels, key, placement) {
            Ok(true) => return None,
            Ok(false) => blocker = "Already there",
            Err(_) => blocker = "Cannot move it there",
        }
    }
    Some(blocker)
}

/// Whether [`move_panel`] can move the panel, see [`move_panel_blocker`].
pub(crate) fn move_panel_available(
    In(args): In<ActionArgs>,
    panels: Res<InspectorPanels>,
    docks: Query<&DockTree, With<InspectorDock>>,
) -> bool {
    move_panel_blocker(&args, &panels, &docks).is_none()
}

/// Why [`move_panel`] cannot move the panel of the `key` argument.
pub(crate) fn move_panel_unavailable_reason(
    In(args): In<ActionArgs>,
    panels: Res<InspectorPanels>,
    docks: Query<&DockTree, With<InspectorDock>>,
) -> Option<String> {
    move_panel_blocker(&args, &panels, &docks).map(Into::into)
}

/// Keeps the context menu of each tab header of an [`InspectorDock`] pointing at its panel.
pub(crate) fn sync_tab_context_menus(
    docks: Query<Ref<DockTree>, With<InspectorDock>>,
    tabs: Query<(Entity, &DockTabBinding, Option<&ActionContextMenu>)>,
    mut commands: Commands,
) {
    for (header, binding, menu) in &tabs {
        let Ok(tree) = docks.get(binding.dock) else {
            continue;
        };
        if !tree.is_changed() && menu.is_some() {
            continue;
        }
        let Some(key) = tree
            .tabs()
            .find(|(_, tab)| tab.id == binding.tab)
            .map(|(_, tab)| tab.panel.as_str())
        else {
            continue;
        };
        let wanted =
            ActionContextMenu::new(PANEL_CONTEXT).with_args(ActionArgs::new().with("key", key));
        if menu != Some(&wanted) {
            commands.entity(header).insert(wanted);
        }
    }
}

fn new_group_sizes(
    tree: &DockTree,
    group: DockNodeId,
    center: DockNodeId,
    placement: InspectorPanelPlacement,
) -> Option<(DockNodeId, Vec<f32>)> {
    let split = tree.parent_of(group)?;
    let children = tree.node(split).and_then(DockNode::as_split)?.children();
    let holds_center =
        |node| core::iter::successors(Some(center), |&n| tree.parent_of(n)).any(|n| n == node);
    let center_size = children.iter().find(|child| holds_center(child.node))?.size;
    let sizes = children
        .iter()
        .map(|child| {
            if child.node == group {
                center_size * placement.share_of_center()
            } else {
                child.size
            }
        })
        .collect();
    Some((split, sizes))
}

/// The layout an [`InspectorDock`] starts with: the open panels of `panels` in the groups of their
/// [`InspectorPanelPlacement`] around a persistent center group that holds no tabs.
pub fn inspector_dock_tree(panels: &InspectorPanels) -> Result<DockTree, DockError> {
    let mut tree = DockTree::new();
    let center = tree.root();
    tree.set_persistent(center, true)?;
    for (key, panel) in panels.iter() {
        if !panels.is_closed(key) {
            add_panel(&mut tree, panels, center, key, panel.placement())?;
        }
    }
    Ok(tree)
}

/// A dock that grows to fill its parent and shows the open panels of [`InspectorPanels`], laid
/// out by [`inspector_dock_tree`].
///
/// It does not catch the pointer outside its groups and splitters, and its center group stays
/// see-through while it holds no tabs.
pub fn inspector_dock() -> impl Scene {
    bsn! {
        InspectorDock
        FeathersDock
        template(|context| Ok(inspector_dock_tree(
            context.entity.world().resource::<InspectorPanels>()
        )?))
        Node {
            flex_grow: 1.0,
            min_width: px(0),
            min_height: px(0),
        }
        InheritableThemeTextColor(tokens::TEXT_MAIN)
        Pickable::IGNORE
        on(dock_self_update)
    }
}

/// A "Panel" menu listing the registered panels, with a check mark on the open ones.
///
/// Each entry runs [`TogglePanel`]. After a separator, an entry runs [`ResetLayout`]. The menu
/// is empty while no panel is registered. The menu button takes `variant` and `font_size`, and
/// shows a chevron after its caption when `arrow` is true.
pub fn panel_menu(variant: ButtonVariant, arrow: bool, font_size: FontSize) -> impl Scene {
    bsn! {
        @FeathersMenu
        Children [
            @FeathersMenuButton {
                @caption: bsn! { @caption("Panel") },
                @arrow: {arrow},
            }
            variant
            InheritableFont {
                font_size: {font_size},
            }
            --
            @FeathersMenuPopup
            PanelMenu
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf_of(tree: &DockTree, key: &str) -> DockNodeId {
        tree.find_panel(key).unwrap().0
    }

    #[test]
    fn a_panel_added_to_an_older_layout_gets_a_group_on_its_own_side() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::RESOURCES, InspectorPanel::resources())
            .register(
                InspectorPanels::OBSERVERS,
                InspectorPanel::new(
                    "Observers",
                    InspectorPanelPlacement::Left,
                    observer_list_body,
                ),
            )
            .register(InspectorPanels::DETAILS, InspectorPanel::details());
        let mut tree = inspector_dock_tree(&panels).unwrap();
        let left = leaf_of(&tree, InspectorPanels::ENTITIES);
        assert_eq!(leaf_of(&tree, InspectorPanels::OBSERVERS), left);

        panels
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .register(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes());
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &panels,
            center,
            InspectorPanels::ARCHETYPES,
            InspectorPanelPlacement::Bottom,
        )
        .unwrap();
        let archetypes = leaf_of(&tree, InspectorPanels::ARCHETYPES);
        assert_ne!(archetypes, left);
        assert_eq!(
            side_of(&tree, archetypes, center),
            Some(InspectorPanelPlacement::Bottom)
        );
        assert_eq!(
            side_of(&tree, left, center),
            Some(InspectorPanelPlacement::Left)
        );
        assert_eq!(
            side_of(&tree, leaf_of(&tree, InspectorPanels::DETAILS), center),
            Some(InspectorPanelPlacement::Right)
        );
    }

    #[test]
    fn a_panel_joins_the_group_on_its_side_where_its_placement_is_the_majority() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .register(InspectorPanels::DETAILS, InspectorPanel::details());
        let mut tree = inspector_dock_tree(&panels).unwrap();
        panels.register(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes());
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &panels,
            center,
            InspectorPanels::ARCHETYPES,
            InspectorPanelPlacement::Bottom,
        )
        .unwrap();
        assert_eq!(
            leaf_of(&tree, InspectorPanels::ARCHETYPES),
            leaf_of(&tree, InspectorPanels::OBSERVERS)
        );
    }
}
