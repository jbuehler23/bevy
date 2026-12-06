//! The registry of inspector panels and the docks that show them.
//!
//! Every [presentation](crate::presentation) shows the panels in [`InspectorPanels`] in an
//! [`InspectorDock`]. [`InspectorDefaultPanelsPlugin`] registers the inspector's own panels there,
//! and apps or other crates can add their own with
//! [`register_inspector_panel`](InspectorPanelAppExt::register_inspector_panel).
//!
//! The Panel menu of [`panel_menu`] lists the registered panels and runs [`TogglePanel`] on them,
//! and after them [`ResetLayout`].
//! The [`OpenPanel`](crate::OpenPanel), [`ClosePanel`](crate::ClosePanel) and [`TogglePanel`] operations trigger [`OpenInspectorPanel`] and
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
use bevy_operations::{
    Operation, OperationArgs, OperationContextMenu, OperationMenuItem, OperationResult,
    OperationTooltipOptions, RunOperation,
};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::FontSize;
use bevy_ui::{px, widget::ImageNode, BackgroundColor, Checked, Display, Node, UiRect};
use bevy_ui_widgets::{
    dock_self_update, ControlOrientation, DockEdge, DockError, DockLeaf, DockNode, DockNodeBinding,
    DockNodeId, DockPanelContent, DockPanelTitle, DockTabBinding, DockTree, SplitPane, TabList,
};

use crate::{
    archetype_list::archetype_list_body,
    details_panel::details_body,
    diagnostic_list::diagnostic_list_body,
    entity_tree::entity_tree_body,
    icons,
    observer_list::observer_list_body,
    operation_menu::operation_menu_scenes,
    operations::{ResetLayout, TogglePanel, PANEL_CONTEXT},
    pane_header::CenterHeaderRow,
    query_list::query_list_body,
    relationship_graph::relationship_graph_body,
    resource_list::resource_list_body,
    schedule_list::schedule_list_body,
};

/// Marker for a dock that shows the panels in [`InspectorPanels`].
///
/// Its tabs follow the open and closed state of the panels, their content is built from the
/// registry, and the group that holds no tabs is see-through. Spawn one with [`inspector_dock`].
#[derive(Component, Clone, Copy, Debug, Default)]
#[require(EdgeGroupPanels)]
pub struct InspectorDock;

/// Where a panel goes in an [`InspectorDock`], at an edge of the whole dock or relative to the
/// panel registered under another key.
///
/// The reference is looked up when the panel is placed, as a dock is built or after the panel is
/// registered or opened while a dock exists, so panels registered before then can refer to each
/// other in any order. In a cycle, the first panel registered is placed as if its reference were
/// missing. A panel whose reference has no tab in the dock at that time, or that is placed within
/// [`InspectorPanels::APP`], goes to the dock edge on that side instead and stays there. For
/// [`Within`](Self::Within) that is the edge its reference goes to by its own placement when the
/// reference is registered, and the bottom edge otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectorPanelPlacement {
    /// In a group at this edge of the dock, which the panels placed at the same edge share. Left
    /// and right groups span the full height of the dock, and top and bottom groups span the
    /// column between them that holds the app view.
    Edge(DockEdge),
    /// As the last tab of the group that holds the panel with this key.
    Within(String),
    /// In a new group at this edge of the group that holds the panel with this key.
    Beside(String, DockEdge),
}

impl InspectorPanelPlacement {
    /// Places a panel at an edge of the dock.
    pub fn edge(edge: DockEdge) -> Self {
        Self::Edge(edge)
    }

    /// Places a panel in the group that holds the panel with `key`.
    pub fn within(key: impl Into<String>) -> Self {
        Self::Within(key.into())
    }

    /// Places a panel in a new group at an edge of the group that holds the panel with `key`.
    pub fn beside(key: impl Into<String>, edge: DockEdge) -> Self {
        Self::Beside(key.into(), edge)
    }

    pub(crate) fn reference(&self) -> Option<&str> {
        match self {
            Self::Edge(_) => None,
            Self::Within(key) | Self::Beside(key, _) => Some(key),
        }
    }

    pub(crate) fn side(&self) -> DockEdge {
        match self {
            Self::Edge(edge) | Self::Beside(_, edge) => *edge,
            Self::Within(_) => DockEdge::Bottom,
        }
    }
}

/// The keys of the panels placed at an edge of a dock, with that edge. A panel placed at an edge
/// joins a group on that side of the center that holds one of them.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct EdgeGroupPanels(Vec<(String, DockEdge)>);

impl EdgeGroupPanels {
    fn group(&self, tree: &DockTree, edge: DockEdge, except: Option<&str>) -> Option<DockNodeId> {
        let center = center_group(tree)?;
        tree.tabs()
            .filter(|(group, tab)| {
                let key = tab.panel.as_str();
                *group != center && except != Some(key) && self.edge_of(key) == Some(edge)
            })
            .map(|(group, _)| group)
            .find(|group| side_of(tree, *group, center) == Some(edge))
    }

    fn is_group(&self, tree: &DockTree, group: DockNodeId, edge: DockEdge) -> bool {
        let (Some(center), Some(leaf)) = (center_group(tree), tree.leaf(group)) else {
            return false;
        };
        group != center
            && leaf
                .tabs()
                .iter()
                .any(|tab| self.edge_of(tab.panel.as_str()) == Some(edge))
            && side_of(tree, group, center) == Some(edge)
    }

    fn edge_of(&self, key: &str) -> Option<DockEdge> {
        self.0
            .iter()
            .find(|(recorded, _)| recorded == key)
            .map(|(_, edge)| *edge)
    }

    fn record(&mut self, key: &str, edge: Option<DockEdge>) {
        self.0.retain(|(recorded, _)| recorded != key);
        if let Some(edge) = edge {
            self.0.push((key.into(), edge));
        }
    }
}

/// The dock edge named `"left"`, `"right"`, `"top"` or `"bottom"`.
pub(crate) fn edge_from_name(name: &str) -> Option<DockEdge> {
    match name {
        "left" => Some(DockEdge::Left),
        "right" => Some(DockEdge::Right),
        "top" => Some(DockEdge::Top),
        "bottom" => Some(DockEdge::Bottom),
        _ => None,
    }
}

/// The name of `edge`, as [`edge_from_name`] reads it.
pub(crate) fn edge_name(edge: DockEdge) -> &'static str {
    match edge {
        DockEdge::Left => "left",
        DockEdge::Right => "right",
        DockEdge::Top => "top",
        DockEdge::Bottom => "bottom",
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

    /// Where the panel goes in a dock.
    pub fn placement(&self) -> &InspectorPanelPlacement {
        &self.placement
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
    /// The inspector's entity tree, placed at the left edge.
    pub fn entities() -> Self {
        Self::new(
            "Entities",
            InspectorPanelPlacement::edge(DockEdge::Left),
            entity_tree_body,
        )
        .with_icon(icons::ENTITIES_PANEL)
    }

    /// The inspector's list of the world's resources, placed within the entity tree's group.
    pub fn resources() -> Self {
        Self::new(
            "Resources",
            InspectorPanelPlacement::within(InspectorPanels::ENTITIES),
            resource_list_body,
        )
        .with_icon(icons::RESOURCES_PANEL)
    }

    /// The inspector's list of the world's observers, placed at the bottom edge. It has no icon.
    pub fn observers() -> Self {
        Self::new(
            "Observers",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            observer_list_body,
        )
    }

    /// The inspector's list of the world's archetypes, placed at the bottom edge. It has no icon.
    pub fn archetypes() -> Self {
        Self::new(
            "Archetypes",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            archetype_list_body,
        )
    }

    /// The inspector's tree of the world's schedules and their systems, placed at the bottom
    /// edge. It has no icon.
    pub fn schedules() -> Self {
        Self::new(
            "Schedules",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            schedule_list_body,
        )
    }

    /// The inspector's list of the world's diagnostics, placed at the bottom edge. It has no
    /// icon.
    pub fn diagnostics() -> Self {
        Self::new(
            "Diagnostics",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            diagnostic_list_body,
        )
    }

    /// The inspector's list of the entities with a set of components, placed at the bottom edge.
    /// It has no icon.
    pub fn query() -> Self {
        Self::new(
            "Query",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            query_list_body,
        )
    }

    /// The inspector's graph of the selected entity's relationships, placed at the bottom edge.
    /// It has no icon.
    pub fn relationships() -> Self {
        Self::new(
            "Relationships",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            relationship_graph_body,
        )
    }

    /// The inspector's details of the selected entity, placed at the right edge.
    pub fn details() -> Self {
        Self::new(
            "Details",
            InspectorPanelPlacement::edge(DockEdge::Right),
            details_body,
        )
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
/// It starts empty. Registration order is the order of tabs in a group, and a panel placed within
/// another follows it. It also keeps the keys of closed panels, which every dock leaves out.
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
    /// The key of the diagnostic list panel, which
    /// [`InspectorDiagnosticsPlugin`](crate::diagnostic_list::InspectorDiagnosticsPlugin)
    /// registers.
    pub const DIAGNOSTICS: &'static str = "inspector.diagnostics";
    /// The key of the query list panel, which
    /// [`InspectorQueryPlugin`](crate::query_list::InspectorQueryPlugin) registers.
    pub const QUERY: &'static str = "inspector.query";
    /// The key of the relationship graph panel, which
    /// [`InspectorRelationshipGraphPlugin`](crate::relationship_graph::InspectorRelationshipGraphPlugin)
    /// registers.
    pub const RELATIONSHIPS: &'static str = "inspector.relationships";
    /// The key of the group in the middle that shows the app. It is not a panel, so it cannot be
    /// registered or closed.
    pub const APP: &'static str = "inspector.app";

    /// Registers a panel under `key`. A panel registered again replaces its title and content in
    /// open tabs, which stay where they are when the placement changes. A panel under
    /// [`APP`](Self::APP) is not registered.
    pub fn register(&mut self, key: impl Into<String>, panel: InspectorPanel) -> &mut Self {
        let key = key.into();
        if key == Self::APP {
            warn!("No inspector panel can be registered under {}.", Self::APP);
            return self;
        }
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
    ///
    /// A panel registered while a dock exists is added to it at the panel's placement. A panel
    /// registered again has its open tab rebuilt with the new title and content, and the tab
    /// stays where it is.
    ///
    /// ```
    /// # use bevy_app::App;
    /// # use bevy_inspector::{
    /// #     InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels,
    /// # };
    /// # use bevy_scene::{bsn, Scene};
    /// # use bevy_ui::Node;
    /// # fn stats() -> impl Scene { bsn! { Node } }
    /// App::new().register_inspector_panel(
    ///     "app.stats",
    ///     InspectorPanel::new(
    ///         "Stats",
    ///         InspectorPanelPlacement::within(InspectorPanels::DETAILS),
    ///         stats,
    ///     ),
    /// );
    /// ```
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
/// A closed panel is placed again at its [`InspectorPanelPlacement`], and a closed key with no
/// registration goes to the group at the bottom edge. With a [`group`](Self::group), the dock of that group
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
    mut docks: Query<(&mut DockTree, &mut EdgeGroupPanels), With<InspectorDock>>,
) -> bevy_ecs::error::Result {
    for (mut tree, mut edge_panels) in &mut docks {
        follow_panels(&panels, &mut tree, &mut edge_panels)?;
    }
    Ok(())
}

/// Removes the tabs of closed panels from `tree` and adds the open panels it lacks.
pub(crate) fn follow_panels(
    panels: &InspectorPanels,
    tree: &mut DockTree,
    edge_panels: &mut EdgeGroupPanels,
) -> Result<(), DockError> {
    for key in &panels.closed {
        remove_tabs(tree, key)?;
    }
    let Some(center) = center_group(tree) else {
        return Ok(());
    };
    add_missing_panels(tree, edge_panels, panels, center)
}

/// Adds the open panels of `panels` that `tree` lacks, each after the panel it refers to when
/// that one is added too.
fn add_missing_panels(
    tree: &mut DockTree,
    edge_panels: &mut EdgeGroupPanels,
    panels: &InspectorPanels,
    center: DockNodeId,
) -> Result<(), DockError> {
    let mut pending: Vec<(&str, &InspectorPanel)> = panels
        .iter()
        .filter(|(key, _)| !panels.is_closed(key) && tree.find_panel(key).is_none())
        .collect();
    while !pending.is_empty() {
        let waits = |panel: &InspectorPanel| {
            panel
                .placement()
                .reference()
                .is_some_and(|reference| pending.iter().any(|(key, _)| *key == reference))
        };
        let next = pending
            .iter()
            .position(|(_, panel)| !waits(panel))
            .unwrap_or(0);
        let (key, panel) = pending.remove(next);
        add_panel(tree, edge_panels, panels, center, key, panel.placement())?;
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
    mut docks: Query<(Entity, &mut DockTree, &mut EdgeGroupPanels), With<InspectorDock>>,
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
        .map(|panel| panel.placement().clone())
        .or_else(|| was_closed.then(|| InspectorPanelPlacement::edge(DockEdge::Bottom)));
    for (dock, mut tree, mut edge_panels) in &mut docks {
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
            let (Some(placement), Some(center)) = (placement.as_ref(), center_group(&tree)) else {
                continue;
            };
            add_panel(&mut tree, &mut edge_panels, &panels, center, key, placement)?;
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

pub(crate) fn open_panel(In(args): In<OperationArgs>, mut commands: Commands) -> OperationResult {
    let Some(key) = args.get_str("key") else {
        return OperationResult::Canceled;
    };
    let mut open = OpenInspectorPanel::new(key);
    open.group = args.get_entity("group");
    commands.trigger(open);
    OperationResult::Finished
}

const NO_DOCK: &str = "Not available without a dock";
const PANE_GONE: &str = "The pane no longer exists";

/// Why [`open_panel`] cannot show the panel in the group of the `group` argument, or `None` when
/// it can: always without a `group` argument, and with one only when it is a group of an
/// [`InspectorDock`].
fn open_panel_blocker(
    args: &OperationArgs,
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
    In(args): In<OperationArgs>,
    docks: Query<&DockTree, With<InspectorDock>>,
    groups: Query<&DockNodeBinding>,
) -> bool {
    open_panel_blocker(&args, &docks, &groups).is_none()
}

/// Why [`open_panel`] cannot show the panel in the group of the `group` argument.
pub(crate) fn open_panel_unavailable_reason(
    In(args): In<OperationArgs>,
    docks: Query<&DockTree, With<InspectorDock>>,
    groups: Query<&DockNodeBinding>,
) -> Option<String> {
    open_panel_blocker(&args, &docks, &groups).map(Into::into)
}

pub(crate) fn close_panel(In(args): In<OperationArgs>, mut commands: Commands) -> OperationResult {
    let Some(key) = args.get_str("key") else {
        return OperationResult::Canceled;
    };
    commands.trigger(CloseInspectorPanel::new(key));
    OperationResult::Finished
}

pub(crate) fn toggle_panel(
    In(args): In<OperationArgs>,
    panels: Res<InspectorPanels>,
    mut commands: Commands,
) -> OperationResult {
    let Some(key) = args.get_str("key") else {
        return OperationResult::Canceled;
    };
    if panels.is_closed(key) {
        commands.trigger(OpenInspectorPanel::new(key));
    } else {
        commands.trigger(CloseInspectorPanel::new(key));
    }
    OperationResult::Finished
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
            items.extend(operation_menu_scenes(alloc::vec![
                OperationMenuItem::Separator,
                OperationMenuItem::Operation {
                    label: ResetLayout::LABEL.into(),
                    run: RunOperation::new::<ResetLayout>(),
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
    let toggle = RunOperation::new::<TogglePanel>().with_args(TogglePanel::args(key.clone()));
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
pub(crate) fn check_menu_item<I, S>(
    title: String,
    icon: S,
    item: I,
    run: RunOperation,
) -> impl Scene
where
    I: Component + Clone + Unpin,
    S: Scene,
{
    let tooltip = OperationTooltipOptions::MENU_ITEM;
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

/// The dock edge a panel at `placement` goes to when it is not placed relative to another panel:
/// the edge it names, or the edge of the panel it refers to by that panel's own placement, or the
/// edge a dock falls back to when the reference is not registered or the references go round in a
/// cycle.
pub(crate) fn default_edge(
    panels: &InspectorPanels,
    placement: &InspectorPanelPlacement,
) -> DockEdge {
    let mut current = placement;
    for _ in 0..=panels.iter().count() {
        let (InspectorPanelPlacement::Within(reference)
        | InspectorPanelPlacement::Beside(reference, _)) = current
        else {
            return current.side();
        };
        match panels.get(reference) {
            Some(panel) if reference != InspectorPanels::APP => current = panel.placement(),
            _ => return current.side(),
        }
    }
    placement.side()
}

fn add_panel(
    tree: &mut DockTree,
    edge_panels: &mut EdgeGroupPanels,
    panels: &InspectorPanels,
    center: DockNodeId,
    key: &str,
    placement: &InspectorPanelPlacement,
) -> Result<(), DockError> {
    let reference = match placement {
        InspectorPanelPlacement::Beside(reference, _) if reference == InspectorPanels::APP => {
            Some(center)
        }
        InspectorPanelPlacement::Within(reference) if reference == InspectorPanels::APP => None,
        _ => placement
            .reference()
            .and_then(|reference| tree.find_panel(reference))
            .map(|(group, _)| group),
    };
    match (placement, reference) {
        (InspectorPanelPlacement::Within(reference), Some(group)) => {
            let edge = edge_panels.edge_of(reference);
            edge_panels.record(key, edge);
            add_inactive_tab(tree, group, key)
        }
        (InspectorPanelPlacement::Beside(reference, edge), Some(group)) => {
            edge_panels.record(key, None);
            let (new_group, _) = tree.split(group, *edge, key)?;
            if reference == InspectorPanels::APP {
                set_share_of_center(tree, new_group, center, *edge);
            }
            Ok(())
        }
        _ => {
            let edge = match placement {
                InspectorPanelPlacement::Within(_) => default_edge(panels, placement),
                _ => placement.side(),
            };
            edge_panels.record(key, Some(edge));
            if let Some(group) = edge_panels.group(tree, edge, None) {
                return add_inactive_tab(tree, group, key);
            }
            let target = edge_target(tree, edge_panels, center, edge);
            let (group, _) = tree.split(target, edge, key)?;
            set_share_of_center(tree, group, center, edge);
            Ok(())
        }
    }
}

fn add_inactive_tab(tree: &mut DockTree, group: DockNodeId, key: &str) -> Result<(), DockError> {
    let active = tree.leaf(group).and_then(DockLeaf::active);
    tree.add_tab(group, key)?;
    if let Some(active) = active {
        tree.set_active(group, active)?;
    }
    Ok(())
}

/// The side of `center` that `leaf` is on, as the edge of the split they share.
fn side_of(tree: &DockTree, leaf: DockNodeId, center: DockNodeId) -> Option<DockEdge> {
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
    Some(match (split.orientation(), before) {
        (ControlOrientation::Horizontal, true) => DockEdge::Left,
        (ControlOrientation::Horizontal, false) => DockEdge::Right,
        (ControlOrientation::Vertical, true) => DockEdge::Top,
        (ControlOrientation::Vertical, false) => DockEdge::Bottom,
    })
}

fn set_share_of_center(tree: &mut DockTree, group: DockNodeId, center: DockNodeId, edge: DockEdge) {
    if let Some((split, sizes)) = new_group_sizes(tree, group, center, edge) {
        tree.set_sizes(split, &sizes).ok();
    }
}

/// Moves the tab of the panel under `key` to the group at `edge` of the dock, chosen as for a
/// panel placed at that edge, and makes it active. Returns whether it moved.
pub(crate) fn move_panel_tab(
    tree: &mut DockTree,
    edge_panels: &mut EdgeGroupPanels,
    key: &str,
    edge: DockEdge,
) -> Result<bool, DockError> {
    let (Some((leaf, tab)), Some(center)) = (tree.find_panel(key), center_group(tree)) else {
        return Ok(false);
    };
    if edge_panels.is_group(tree, leaf, edge) {
        return Ok(false);
    }
    match edge_panels.group(tree, edge, Some(key)) {
        Some(group) if group == leaf => Ok(false),
        Some(group) => {
            tree.move_tab(tab, group, None)?;
            edge_panels.record(key, Some(edge));
            Ok(true)
        }
        None => {
            let alone = tree.leaf(leaf).is_some_and(|leaf| leaf.tabs().len() == 1);
            let target = edge_target(tree, edge_panels, center, edge);
            if alone && at_edge(tree, leaf, target, edge) {
                return Ok(false);
            }
            let group = tree.move_tab_to_edge(tab, target, edge)?;
            set_share_of_center(tree, group, center, edge);
            edge_panels.record(key, Some(edge));
            Ok(true)
        }
    }
}

/// The node a new group at `edge` of the dock splits: the root for the left and right edges, so
/// those groups span the full height, and the middle column for the top and bottom edges.
fn edge_target(
    tree: &DockTree,
    edge_panels: &EdgeGroupPanels,
    center: DockNodeId,
    edge: DockEdge,
) -> DockNodeId {
    match edge {
        DockEdge::Left | DockEdge::Right => tree.root(),
        DockEdge::Top | DockEdge::Bottom => middle_column(tree, edge_panels, center),
    }
}

/// The largest part of the dock around the center group that holds no left or right edge group:
/// the app view and what is placed above, below or beside it between the side groups.
fn middle_column(tree: &DockTree, edge_panels: &EdgeGroupPanels, center: DockNodeId) -> DockNodeId {
    let side_groups: Vec<DockNodeId> = tree
        .leaves()
        .map(|(leaf, _)| leaf)
        .filter(|leaf| {
            edge_panels.is_group(tree, *leaf, DockEdge::Left)
                || edge_panels.is_group(tree, *leaf, DockEdge::Right)
        })
        .collect();
    let holds_side_group = |node: DockNodeId| {
        side_groups.iter().any(|leaf| {
            core::iter::successors(Some(*leaf), |&n| tree.parent_of(n)).any(|n| n == node)
        })
    };
    let mut column = center;
    while let Some(parent) = tree.parent_of(column) {
        if holds_side_group(parent) {
            break;
        }
        column = parent;
    }
    column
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

/// Moves the open panel under the `key` argument to the group at the dock edge named by the
/// `placement` argument, `"left"`, `"right"`, `"top"` or `"bottom"`, in every [`InspectorDock`].
/// Canceled when it moved nowhere.
pub(crate) fn move_panel(
    In(args): In<OperationArgs>,
    mut docks: Query<(&mut DockTree, &mut EdgeGroupPanels), With<InspectorDock>>,
) -> OperationResult {
    let (Some(key), Some(edge)) = (
        args.get_str("key"),
        args.get_str("placement").and_then(edge_from_name),
    ) else {
        return OperationResult::Canceled;
    };
    let mut moved = false;
    for (mut tree, mut edge_panels) in &mut docks {
        let mut moved_tree = tree.bypass_change_detection().clone();
        let mut moved_edges = edge_panels.bypass_change_detection().clone();
        match move_panel_tab(&mut moved_tree, &mut moved_edges, key, edge) {
            Ok(true) => {
                *tree = moved_tree;
                *edge_panels = moved_edges;
                moved = true;
            }
            Ok(false) => {}
            Err(error) => warn!("failed to move inspector panel `{key}`: {error}"),
        }
    }
    if moved {
        OperationResult::Finished
    } else {
        OperationResult::Canceled
    }
}

/// Why [`move_panel`] cannot move the panel of the `key` argument to the `placement` argument,
/// or `None` when it can.
fn move_panel_blocker(
    args: &OperationArgs,
    docks: &Query<(&DockTree, &EdgeGroupPanels), With<InspectorDock>>,
) -> Option<&'static str> {
    let Some(key) = args.get_str("key") else {
        return Some("No panel given");
    };
    let Some(edge) = args.get_str("placement").and_then(edge_from_name) else {
        return Some("Unknown placement");
    };
    if docks.is_empty() {
        return Some(NO_DOCK);
    }
    let mut blocker = "The panel is closed";
    for (tree, edge_panels) in docks {
        if tree.find_panel(key).is_none() {
            continue;
        }
        if center_group(tree).is_none() {
            blocker = "The dock has no center pane";
            continue;
        }
        match move_panel_tab(&mut tree.clone(), &mut edge_panels.clone(), key, edge) {
            Ok(true) => return None,
            Ok(false) => blocker = "Already there",
            Err(_) => blocker = "Cannot move it there",
        }
    }
    Some(blocker)
}

/// Whether [`move_panel`] can move the panel, see [`move_panel_blocker`].
pub(crate) fn move_panel_available(
    In(args): In<OperationArgs>,
    docks: Query<(&DockTree, &EdgeGroupPanels), With<InspectorDock>>,
) -> bool {
    move_panel_blocker(&args, &docks).is_none()
}

/// Why [`move_panel`] cannot move the panel of the `key` argument.
pub(crate) fn move_panel_unavailable_reason(
    In(args): In<OperationArgs>,
    docks: Query<(&DockTree, &EdgeGroupPanels), With<InspectorDock>>,
) -> Option<String> {
    move_panel_blocker(&args, &docks).map(Into::into)
}

/// Keeps the context menu of each tab header of an [`InspectorDock`] pointing at its panel.
pub(crate) fn sync_tab_context_menus(
    docks: Query<Ref<DockTree>, With<InspectorDock>>,
    tabs: Query<(Entity, &DockTabBinding, Option<&OperationContextMenu>)>,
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
        let wanted = OperationContextMenu::new(PANEL_CONTEXT)
            .with_args(OperationArgs::new().with("key", key));
        if menu != Some(&wanted) {
            commands.entity(header).insert(wanted);
        }
    }
}

fn new_group_sizes(
    tree: &DockTree,
    group: DockNodeId,
    center: DockNodeId,
    edge: DockEdge,
) -> Option<(DockNodeId, Vec<f32>)> {
    let split = tree.parent_of(group)?;
    let children = tree.node(split).and_then(DockNode::as_split)?.children();
    let holds_center =
        |node| core::iter::successors(Some(center), |&n| tree.parent_of(n)).any(|n| n == node);
    let center_size = children.iter().find(|child| holds_center(child.node))?.size;
    let share_of_center = match edge {
        DockEdge::Right => 1.3 / 3.0,
        DockEdge::Left | DockEdge::Top | DockEdge::Bottom => 1.0 / 3.0,
    };
    let sizes = children
        .iter()
        .map(|child| {
            if child.node == group {
                center_size * share_of_center
            } else {
                child.size
            }
        })
        .collect();
    Some((split, sizes))
}

/// The layout an [`InspectorDock`] starts with: the open panels of `panels` at their
/// [`InspectorPanelPlacement`] around a persistent center group that holds no tabs.
pub fn inspector_dock_tree(panels: &InspectorPanels) -> Result<DockTree, DockError> {
    inspector_dock_layout(panels).map(|(tree, _)| tree)
}

/// The layout of [`inspector_dock_tree`] with the panels it placed at an edge of the dock.
pub(crate) fn inspector_dock_layout(
    panels: &InspectorPanels,
) -> Result<(DockTree, EdgeGroupPanels), DockError> {
    let mut tree = DockTree::new();
    let mut edge_panels = EdgeGroupPanels::default();
    let center = tree.root();
    tree.set_persistent(center, true)?;
    add_missing_panels(&mut tree, &mut edge_panels, panels, center)?;
    Ok((tree, edge_panels))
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
        template(|context| {
            let (tree, edge_panels) =
                inspector_dock_layout(context.entity.world().resource::<InspectorPanels>())?;
            context.entity.insert(edge_panels);
            Ok(tree)
        })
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
                    InspectorPanelPlacement::edge(DockEdge::Left),
                    observer_list_body,
                ),
            )
            .register(InspectorPanels::DETAILS, InspectorPanel::details());
        let (mut tree, mut edge_panels) = inspector_dock_layout(&panels).unwrap();
        let left = leaf_of(&tree, InspectorPanels::ENTITIES);
        assert_eq!(leaf_of(&tree, InspectorPanels::OBSERVERS), left);

        panels
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .register(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes());
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &mut edge_panels,
            &panels,
            center,
            InspectorPanels::ARCHETYPES,
            &InspectorPanelPlacement::edge(DockEdge::Bottom),
        )
        .unwrap();
        let archetypes = leaf_of(&tree, InspectorPanels::ARCHETYPES);
        assert_ne!(archetypes, left);
        assert_eq!(side_of(&tree, archetypes, center), Some(DockEdge::Bottom));
        assert_eq!(side_of(&tree, left, center), Some(DockEdge::Left));
        assert_eq!(
            side_of(&tree, leaf_of(&tree, InspectorPanels::DETAILS), center),
            Some(DockEdge::Right)
        );
    }

    #[test]
    fn a_panel_at_an_edge_joins_the_group_of_the_panels_placed_at_that_edge() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .register(InspectorPanels::DETAILS, InspectorPanel::details());
        let (mut tree, mut edge_panels) = inspector_dock_layout(&panels).unwrap();
        panels.register(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes());
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &mut edge_panels,
            &panels,
            center,
            InspectorPanels::ARCHETYPES,
            &InspectorPanelPlacement::edge(DockEdge::Bottom),
        )
        .unwrap();
        assert_eq!(
            leaf_of(&tree, InspectorPanels::ARCHETYPES),
            leaf_of(&tree, InspectorPanels::OBSERVERS)
        );
    }

    #[test]
    fn a_tab_dragged_to_another_side_does_not_take_its_edge_group_with_it() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::DETAILS, InspectorPanel::details());
        let (mut tree, mut edge_panels) = inspector_dock_layout(&panels).unwrap();
        let left = leaf_of(&tree, InspectorPanels::ENTITIES);
        let (_, details) = tree.find_panel(InspectorPanels::DETAILS).unwrap();
        tree.move_tab(details, left, None).unwrap();
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &mut edge_panels,
            &panels,
            center,
            "app.stats",
            &InspectorPanelPlacement::edge(DockEdge::Right),
        )
        .unwrap();
        let stats = leaf_of(&tree, "app.stats");
        assert_ne!(stats, left);
        assert_eq!(side_of(&tree, stats, center), Some(DockEdge::Right));
    }

    #[test]
    fn moving_a_tab_to_an_edge_joins_that_edge_group_and_records_it_there() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::RESOURCES, InspectorPanel::resources())
            .register(InspectorPanels::DETAILS, InspectorPanel::details())
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers());
        let (mut tree, mut edge_panels) = inspector_dock_layout(&panels).unwrap();
        let bottom = leaf_of(&tree, InspectorPanels::OBSERVERS);
        assert!(move_panel_tab(
            &mut tree,
            &mut edge_panels,
            InspectorPanels::ENTITIES,
            DockEdge::Bottom
        )
        .unwrap());
        assert_eq!(leaf_of(&tree, InspectorPanels::ENTITIES), bottom);
        assert!(!move_panel_tab(
            &mut tree,
            &mut edge_panels,
            InspectorPanels::ENTITIES,
            DockEdge::Bottom
        )
        .unwrap());

        assert!(move_panel_tab(
            &mut tree,
            &mut edge_panels,
            InspectorPanels::OBSERVERS,
            DockEdge::Right
        )
        .unwrap());
        assert_eq!(
            leaf_of(&tree, InspectorPanels::OBSERVERS),
            leaf_of(&tree, InspectorPanels::DETAILS)
        );
        let center = center_group(&tree).unwrap();
        add_panel(
            &mut tree,
            &mut edge_panels,
            &panels,
            center,
            "app.log",
            &InspectorPanelPlacement::edge(DockEdge::Bottom),
        )
        .unwrap();
        assert_eq!(leaf_of(&tree, "app.log"), bottom);
    }

    #[test]
    fn a_panel_in_its_default_group_does_not_move_to_the_edge_of_that_group() {
        let mut panels = InspectorPanels::default();
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::RESOURCES, InspectorPanel::resources())
            .register(InspectorPanels::DETAILS, InspectorPanel::details())
            .register(InspectorPanels::OBSERVERS, InspectorPanel::observers())
            .register(InspectorPanels::ARCHETYPES, InspectorPanel::archetypes());
        let (tree, edge_panels) = inspector_dock_layout(&panels).unwrap();
        for (key, edge) in [
            (InspectorPanels::ENTITIES, DockEdge::Left),
            (InspectorPanels::RESOURCES, DockEdge::Left),
            (InspectorPanels::DETAILS, DockEdge::Right),
            (InspectorPanels::OBSERVERS, DockEdge::Bottom),
        ] {
            let mut moved = tree.clone();
            assert!(!move_panel_tab(&mut moved, &mut edge_panels.clone(), key, edge).unwrap());
            assert_eq!(moved, tree, "{key}");
        }
    }

    #[test]
    fn the_default_edge_follows_references_to_registered_panels() {
        let mut panels = InspectorPanels::default();
        let panel = |placement| InspectorPanel::new("Panel", placement, observer_list_body);
        panels
            .register(InspectorPanels::ENTITIES, InspectorPanel::entities())
            .register(InspectorPanels::DETAILS, InspectorPanel::details())
            .register("app.a", panel(InspectorPanelPlacement::within("app.b")))
            .register("app.b", panel(InspectorPanelPlacement::within("app.a")))
            .register(
                "app.c",
                panel(InspectorPanelPlacement::beside("app.d", DockEdge::Left)),
            )
            .register(
                "app.d",
                panel(InspectorPanelPlacement::beside("app.c", DockEdge::Right)),
            )
            .register(
                "app.self",
                panel(InspectorPanelPlacement::within("app.self")),
            );
        let edge = |placement: InspectorPanelPlacement| default_edge(&panels, &placement);
        assert_eq!(
            edge(InspectorPanelPlacement::within(InspectorPanels::ENTITIES)),
            DockEdge::Left
        );
        assert_eq!(
            edge(InspectorPanelPlacement::beside(
                InspectorPanels::DETAILS,
                DockEdge::Bottom
            )),
            DockEdge::Right
        );
        assert_eq!(
            edge(InspectorPanelPlacement::beside(
                InspectorPanels::APP,
                DockEdge::Top
            )),
            DockEdge::Top
        );
        assert_eq!(
            edge(InspectorPanelPlacement::within(InspectorPanels::APP)),
            DockEdge::Bottom
        );
        assert_eq!(
            edge(InspectorPanelPlacement::within("app.missing")),
            DockEdge::Bottom
        );
        assert_eq!(
            edge(InspectorPanelPlacement::beside(
                "app.missing",
                DockEdge::Left
            )),
            DockEdge::Left
        );
        assert_eq!(
            edge(InspectorPanelPlacement::within("app.a")),
            DockEdge::Bottom
        );
        assert_eq!(
            edge(InspectorPanelPlacement::beside("app.c", DockEdge::Top)),
            DockEdge::Top
        );
        assert_eq!(
            edge(InspectorPanelPlacement::within("app.self")),
            DockEdge::Bottom
        );
    }
}
