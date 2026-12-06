//! An entity inspector built on `bevy_ui` and `bevy_feathers`.
//!
//! The inspector presents the data gathered by [`bevy_dev_tools::inspection`] as interactive
//! widgets. This crate provides an entity tree panel, see [`entity_tree`], a list of the local
//! world's resources, see [`resource_list`], a list of the local world's observers, see
//! [`observer_list`], a list of the local world's archetypes, see [`archetype_list`], a tree of the
//! local world's schedules and their systems, see [`schedule_list`], a list of the local world's
//! diagnostics with a graph of each, see [`diagnostic_list`], a list of the local world's entities
//! with a set of components, see [`query_list`], a graph of the selected entity's relationships,
//! see [`relationship_graph`], and a details panel for the selected entity, see
//! [`details_panel`].
//!
//! With the `remote` feature the same panels can inspect a separate running app over the Bevy
//! Remote Protocol, see the `remote` module.
//!
//! Apps are expected to add `bevy_feathers::FeathersPlugins` themselves, alongside
//! [`InspectorPlugin`]. The `inspector` cargo feature of `bevy` instead adds the
//! [`InspectorOverlayPlugin`] and the [`InspectorFloatingPlugin`] to `DefaultPlugins`, so that any
//! app can open the inspector with a key and choose between a dock over the app and a box for
//! each panel.
//!
//! While the inspector is shown in [`InspectorMode::Edit`], clicking an entity in the app selects
//! it, and with the overlay the app sees neither the pointer's clicks nor its hover. That covers
//! every picking event and interaction state. A press on the app is also removed from the left
//! mouse button in [`ButtonInput`](bevy_input::ButtonInput) and from
//! [`Touches`](bevy_input::touch::Touches), so the app's systems from `Update` on do not see it.
//! Hits come from the app's own picking backends. Meshes
//! can be clicked without `MeshPickingPlugin`, and when it is added its settings and filters apply
//! instead. In Edit mode the selected entity is also outlined with a gizmo box.
//! [`InspectorMode::Preview`] leaves the pointer to the app and draws no outline.
//!
//! The inspector's controls run operations, such as [`PlayTime`] and [`TogglePanel`], which
//! other tools can run by id too.
//!
//! With the `settings` cargo feature, an app that adds `InspectorSettingsPlugin` and
//! `bevy_settings::SettingsPlugin` keeps the current presentation, each presentation's dock layout,
//! the floating boxes, the closed panels and the changed key bindings between runs. An app that does not add it saves
//! none of these.

extern crate alloc;

pub mod archetype_list;
pub mod archetypes;
pub mod column_split;
#[cfg(feature = "remote")]
pub mod connection_panel;
pub mod details_panel;
pub mod diagnostic_list;
pub mod diagnostics;
pub mod dock;
pub mod entity_icons;
pub mod entity_query;
pub mod entity_tree;
pub mod floating;
pub mod icons;
pub mod mode_toggle;
pub mod observer_list;
pub mod observers;
pub mod operation_menu;
pub mod operation_tooltip;
mod operations;
mod outline;
pub mod overlay;
mod palette;
pub mod pane_header;
mod picking;
pub mod presentation;
pub mod query_list;
pub mod relationship_graph;
pub mod relationships;
#[cfg(feature = "remote")]
pub mod remote;
pub mod resource_list;
pub mod schedule_list;
pub mod schedules;
#[cfg(feature = "settings")]
pub mod settings;
pub mod time_controls;
pub mod world_tabs;

use alloc::string::{String, ToString};
use core::{fmt::Display, marker::PhantomData};

use bevy_app::{App, First, Plugin, PostUpdate, PreUpdate};
use bevy_asset::embedded_asset;
use bevy_camera::visibility::{Visibility, VisibilitySystems};
use bevy_dev_tools::inspection::label_resolution::LabelResolutionPlugin;
use bevy_ecs::{
    component::{Component, ComponentId, ComponentInfo},
    entity::Entity,
    hierarchy::ChildOf,
    message::MessageUpdateSystems,
    query::{Added, Has, Or, With},
    reflect::{AppTypeRegistry, ReflectResource},
    resource::Resource,
    schedule::{
        common_conditions::{any_match_filter, resource_changed},
        IntoScheduleConfigs, SystemCondition,
    },
    system::{In, IntoSystem, Local, Query, Res, ResMut},
    world::World,
};
use bevy_feathers::FeathersSystems;
use bevy_operations::{OperationsAppExt, OperationsPlugin, RunOperationSystems};
use bevy_picking::{backend::PointerHits, pointer::PointerInput};
use bevy_platform::collections::HashSet;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_text::EditableTextSystems;
use bevy_time::{Real, Time, TimeSystems, Timer, TimerMode};
use bevy_ui::{Display as NodeDisplay, Node, UiSystems};
use bevy_ui_widgets::{DockSystems, SelectedTreeItem};

pub use crate::archetype_list::InspectorArchetypesPlugin;
pub use crate::diagnostic_list::InspectorDiagnosticsPlugin;
pub use crate::dock::{
    inspector_dock, inspector_dock_tree, panel_menu, CloseInspectorPanel,
    InspectorDefaultPanelsPlugin, InspectorDock, InspectorPanel, InspectorPanelAppExt,
    InspectorPanelPlacement, InspectorPanels, OpenInspectorPanel,
};
pub use crate::entity_icons::{EntityIcon, EntityIconAppExt, EntityIcons};
pub use crate::floating::{
    FloatingLayout, FloatingPanelBox, InspectorFloating, InspectorFloatingPlugin,
};
pub use crate::mode_toggle::mode_toggle;
pub use crate::observer_list::InspectorObserversPlugin;
pub use crate::operations::*;
pub use crate::overlay::{InspectorOverlay, InspectorOverlayPlugin};
pub use crate::pane_header::{
    CenterHeaderRow, InspectorCenterHeader, PaneAddButton, PaneGrip, PaneHeader, PaneHeaderSlot,
    PaneSelector, PaneSelectorIcon,
};
pub use crate::presentation::{
    presentation_dropdown, presentation_menu, CurrentPresentation, InspectorLayoutReset,
    InspectorOverlayKey, InspectorPresentation, InspectorPresentationAppExt,
    InspectorPresentationPlugin, InspectorPresentationRoot, InspectorPresentations,
};
pub use crate::query_list::InspectorQueryPlugin;
pub use crate::relationship_graph::InspectorRelationshipGraphPlugin;
pub use crate::schedule_list::InspectorSchedulesPlugin;
#[cfg(feature = "settings")]
pub use crate::settings::InspectorSettingsPlugin;

use crate::column_split::ColumnSplitPlugin;
use crate::details_panel::{
    apply_field_edit, record_tick_time, store_column_splits, sync_details_panel, DetailsCollapsed,
    DetailsColumnSplits, DetailsIndex, DetailsPanelSync, InspectorDetailsBody, TickLog,
};
use crate::entity_tree::{
    reveal_in_tree, sync_entity_tree, sync_entity_tree_filter_input, update_tree_guides,
    EntityTreeFilter, EntityTreeFilterState, EntityTreeSync, InspectorEntityRow,
    InspectorHeaderRow, InspectorTreeView, TreeReveal, TreeRowIndex,
};
use crate::picking::pick_for_inspector;
use crate::resource_list::{
    sync_resource_filter_input, sync_resource_list, InspectorResourceList, InspectorResourceRow,
    ResourceListFilter, ResourceListSync,
};

/// Where the inspector reads its data from.
#[derive(Resource, Debug, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct InspectorSources {
    /// The sources the inspector reads data from
    pub sources: HashSet<InspectorSource>,
}

impl Default for InspectorSources {
    fn default() -> Self {
        InspectorSources::local()
    }
}

impl InspectorSources {
    /// Local inspection
    pub fn local() -> Self {
        let mut t = HashSet::new();
        t.insert(InspectorSource::Local);
        InspectorSources { sources: t }
    }

    /// Remote inspection (main and render)
    #[cfg(feature = "remote")]
    pub fn remote(host: impl Into<String>, main_port: u16, render_port: u16) -> Self {
        let mut t = HashSet::new();
        let host = host.into();
        t.insert(InspectorSource::Remote(remote::RemoteSource::new(
            host.clone(),
            main_port,
            WorldKind::Main,
        )));
        t.insert(InspectorSource::Remote(remote::RemoteSource::new(
            host,
            render_port,
            WorldKind::Render,
        )));
        InspectorSources { sources: t }
    }

    /// Remote inspection (main only)
    #[cfg(feature = "remote")]
    pub fn remote_main(host: impl Into<String>, main_port: u16) -> Self {
        let mut t = HashSet::new();
        t.insert(InspectorSource::Remote(remote::RemoteSource::new(
            host,
            main_port,
            WorldKind::Main,
        )));
        InspectorSources { sources: t }
    }
}

/// The sub app of a remote app
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Reflect, Hash)]
#[reflect(Debug, Default, Clone, PartialEq)]
pub enum WorldKind {
    /// Main subapp
    #[default]
    Main,
    /// Render subapp
    Render,
}

impl Display for WorldKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WorldKind::Main => write!(f, "Main"),
            WorldKind::Render => write!(f, "Render"),
        }
    }
}

/// A single source to read data from
#[derive(Debug, Default, Clone, PartialEq, Copy, Eq, Reflect, Hash)]
#[reflect(Debug, Default, Clone, PartialEq)]
pub enum InspectorSource {
    /// The world the inspector itself runs in.
    #[default]
    Local,
    /// A separate running app, reached over the Bevy Remote Protocol.
    #[cfg(feature = "remote")]
    Remote(remote::RemoteSource),
}

/// The world the panels read: the `RemoteWorld` while the inspector reads from a remote
/// app, and `world` otherwise.
///
/// NOTE: we currently restrict to at most 1x main app and 1x render app.
pub(crate) fn world_to_inspect<'a>(
    world: &'a World,
    inspector_source: &InspectorSource,
) -> &'a World {
    #[cfg(feature = "remote")]
    if let InspectorSource::Remote(rem) = inspector_source
        && let Some(remote) = world.get_resource::<remote::RemoteWorlds>()
    {
        return remote.get(rem.subapp).world();
    }
    let _ = inspector_source;
    world
}

/// An inspected entity, and whether its from the main or render world.
#[derive(Debug, Clone, PartialEq, Eq, Reflect, Hash)]
#[reflect(Debug, Clone, PartialEq)]
pub struct InspectableEntity {
    /// The entity in the remote world
    pub entity: Entity,
    /// Whether its from the main or render world
    pub source: InspectorSource,
}

impl InspectableEntity {
    /// Creates an selection
    pub fn new(entity: Entity, source: InspectorSource) -> Self {
        InspectableEntity { entity, source }
    }
}

/// The entity currently being inspected, as an id in the inspected world.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub struct InspectorSelection(pub Option<InspectableEntity>);

/// Whether the pointer picks entities for the inspector or reaches the app.
///
/// With the overlay shown, the mode decides whether the app sees the pointer at all.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[reflect(Resource, Debug, Default, Clone, PartialEq)]
pub enum InspectorMode {
    /// Clicks in the app select the entity under the cursor, or clear the selection when nothing
    /// is under it. The app sees neither the clicks nor the hover. The selected entity is
    /// outlined.
    #[default]
    Edit,
    /// The pointer reaches the app, nothing is picked and the selection is not outlined.
    Preview,
}

/// The [`ShortName`] of a component type, taken from the type registry where possible.
///
/// [`ComponentInfo::name`] is only populated when the `debug` feature of `bevy_utils` is enabled,
/// so the registered type path is preferred. Different components can share a short name, so it
/// is only used for display.
///
/// [`ShortName`]: bevy_utils::prelude::ShortName
pub(crate) fn component_short_name(world: &World, component_id: ComponentId) -> String {
    let Some(info) = world.components().get_info(component_id) else {
        return component_id.index().to_string();
    };
    info.type_id()
        .and_then(|type_id| {
            let registry = world.get_resource::<AppTypeRegistry>()?.read();
            let registration = registry.get(type_id)?;
            Some(
                registration
                    .type_info()
                    .type_path_table()
                    .short_path()
                    .to_string(),
            )
        })
        .unwrap_or_else(|| ComponentInfo::name(info).shortname().to_string())
}

/// Pacing of the synchronization passes of the panels marked with `M`.
///
/// The first pass runs on the first tick, and a pass also runs on the tick a panel is shown again
/// or a new one is spawned.
#[derive(Resource)]
pub struct PanelSync<M: Component> {
    /// Time between synchronization passes.
    pub timer: Timer,
    marker: PhantomData<fn() -> M>,
}

impl<M: Component> Default for PanelSync<M> {
    fn default() -> Self {
        let mut timer = Timer::from_seconds(0.25, TimerMode::Repeating);
        timer.set_elapsed(timer.duration());
        Self {
            timer,
            marker: PhantomData,
        }
    }
}

impl<M: Component> core::fmt::Debug for PanelSync<M> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PanelSync")
            .field("timer", &self.timer)
            .finish()
    }
}

impl<M: Component> PanelSync<M> {
    /// Forces a synchronization pass on the next tick.
    pub fn set_dirty(&mut self) {
        self.timer.almost_finish();
    }

    /// Advances the timer by the frame's [`Time<Real>`] delta, returning `true` if a pass is due.
    pub(crate) fn tick(world: &mut World) -> bool {
        let delta = world
            .get_resource::<Time<Real>>()
            .map(Time::delta)
            .unwrap_or_default();
        world
            .resource_mut::<Self>()
            .timer
            .tick(delta)
            .just_finished()
    }
}

pub(crate) fn sync_when_shown<M: Component>(
    In(visible): In<bool>,
    mut was_visible: Local<bool>,
    added: Query<(), Added<M>>,
    mut sync: ResMut<PanelSync<M>>,
) {
    if visible && (!*was_visible || !added.is_empty()) {
        let duration = sync.timer.duration();
        sync.timer.set_elapsed(duration);
    }
    *was_visible = visible;
}

/// Returns `true` if an entity with the marker `M` exists with no [`Visibility::Hidden`] or
/// [`Display::None`](NodeDisplay::None) on itself or its ancestors.
pub(crate) fn panel_visible<M: Component>(
    panels: Query<Entity, With<M>>,
    visibilities: Query<&Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panels
        .iter()
        .any(|panel| shown(panel, &visibilities, &nodes, &parents))
}

pub(crate) fn shown(
    entity: Entity,
    visibilities: &Query<&Visibility>,
    nodes: &Query<&Node>,
    parents: &Query<&ChildOf>,
) -> bool {
    core::iter::once(entity)
        .chain(parents.iter_ancestors(entity))
        .all(|entity| {
            visibilities.get(entity) != Ok(&Visibility::Hidden)
                && !nodes
                    .get(entity)
                    .is_ok_and(|node| node.display == NodeDisplay::None)
        })
}

/// Whether `entity` is shown in `world`: neither it nor an ancestor has [`Visibility::Hidden`] or
/// [`Display::None`](NodeDisplay::None).
pub(crate) fn shown_in_world(world: &World, entity: Entity) -> bool {
    let mut current = Some(entity);
    while let Some(entity) = current {
        if world.get::<Visibility>(entity) == Some(&Visibility::Hidden)
            || world
                .get::<Node>(entity)
                .is_some_and(|node| node.display == NodeDisplay::None)
        {
            return false;
        }
        current = world.get::<ChildOf>(entity).map(ChildOf::parent);
    }
    true
}

pub(crate) fn inspector_shown(
    overlays: Query<Entity, Or<(With<InspectorOverlay>, With<InspectorPresentationRoot>)>>,
    panels: Query<
        Entity,
        Or<(
            With<InspectorTreeView>,
            With<InspectorResourceList>,
            With<InspectorDetailsBody>,
        )>,
    >,
    visibilities: Query<&Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    let is_shown = |root: Entity| shown(root, &visibilities, &nodes, &parents);
    if overlays.is_empty() {
        panels.iter().any(is_shown)
    } else {
        overlays.iter().any(is_shown)
    }
}

/// Returns `true` if an entity tree panel is showing.
pub fn entity_tree_visible(
    panels: Query<Entity, With<InspectorTreeView>>,
    visibilities: Query<&Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// Returns `true` if a resource list is showing.
pub fn resource_list_visible(
    panels: Query<Entity, With<InspectorResourceList>>,
    visibilities: Query<&Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

/// Returns `true` if a details panel is showing.
pub fn details_panel_visible(
    panels: Query<Entity, With<InspectorDetailsBody>>,
    visibilities: Query<&Visibility>,
    nodes: Query<&Node>,
    parents: Query<&ChildOf>,
) -> bool {
    panel_visible(panels, visibilities, nodes, parents)
}

fn show_selection_in_lists(
    selection: Res<InspectorSelection>,
    index: Res<TreeRowIndex>,
    mut lists: Query<
        (Entity, &mut SelectedTreeItem, Has<InspectorResourceList>),
        Or<(With<InspectorTreeView>, With<InspectorResourceList>)>,
    >,
    resource_rows: Query<(Entity, &InspectorResourceRow)>,
    header_rows: Query<(), With<InspectorHeaderRow>>,
    parents: Query<&ChildOf>,
) {
    let selection = selection.0.as_ref();
    for (list, mut selected, is_resource_list) in &mut lists {
        let row = if is_resource_list {
            selection
                .filter(|selection| selection.source == InspectorSource::Local)
                .and_then(|selection| {
                    resource_rows
                        .iter()
                        .find(|(entity, row)| {
                            row.inspected == selection.entity
                                && parents
                                    .iter_ancestors(*entity)
                                    .any(|ancestor| ancestor == list)
                        })
                        .map(|(row, ..)| row)
                })
        } else if selection.is_none() && selected.0.is_some_and(|row| header_rows.contains(row)) {
            continue;
        } else {
            selection
                .and_then(|selection| index.row(selection.entity, selection.source))
                .filter(|row| {
                    parents
                        .iter_ancestors(*row)
                        .any(|ancestor| ancestor == list)
                })
        };
        if selected.0 != row {
            selected.0 = row;
        }
    }
}

/// Plugin which registers the inspector resources and the entity tree synchronization systems.
///
/// This plugin does not add the widget plugins the inspector renders with; the app is expected to
/// add `bevy_feathers::FeathersPlugins` as well. Adding this plugin again has no effect.
///
/// It adds [`OperationsPlugin`] if needed and registers the time and mode operations.
///
/// The local tree, resource list and details synchronization systems only run while
/// [`entity_tree_visible`], [`resource_list_visible`] and [`details_panel_visible`] are `true`.
/// The world's change tick is recorded against real time every frame, shown or not, so the
/// details panel can show how long ago a component was added or changed.
pub struct InspectorPlugin;

impl Plugin for InspectorPlugin {
    fn is_unique(&self) -> bool {
        false
    }

    fn finish(&self, app: &mut App) {
        outline::add_outline(app);
        // Plugins are all added by now, so this is where the app's own mesh backend can be found.
        let mesh_backend = app.is_plugin_added::<bevy_picking::mesh_picking::MeshPickingPlugin>();
        app.world_mut()
            .insert_resource(picking::MeshBackendPresent(mesh_backend));
    }

    fn build(&self, app: &mut App) {
        if app.is_plugin_added::<Self>() {
            return;
        }
        if !app.is_plugin_added::<LabelResolutionPlugin>() {
            app.add_plugins(LabelResolutionPlugin);
        }
        if !app.is_plugin_added::<ColumnSplitPlugin>() {
            app.add_plugins(ColumnSplitPlugin);
        }
        if !app.is_plugin_added::<OperationsPlugin>() {
            app.add_plugins(OperationsPlugin);
        }
        app.register_operation::<PlayTime>()
            .register_operation::<PauseTime>()
            .register_operation::<StepTime>()
            .register_operation::<SetInspectorMode>();
        register_inspector_operations(app);
        archetype_list::operations::add_entity_section_jump(app);

        embedded_asset!(app, "assets/icons/eye.png");
        embedded_asset!(app, "assets/icons/eye-closed.png");
        embedded_asset!(app, "assets/icons/filter.png");
        embedded_asset!(app, "assets/icons/pane-relation-view.png");
        embedded_asset!(app, "assets/icons/pane-components-view.png");
        embedded_asset!(app, "assets/icons/pane-components-view-alt.png");
        embedded_asset!(app, "assets/icons/pane-3d-scene-view.png");
        embedded_asset!(app, "assets/icons/primitive-camera.png");
        embedded_asset!(app, "assets/icons/primitive-light.png");
        embedded_asset!(app, "assets/icons/primitive-mesh.png");
        embedded_asset!(app, "assets/icons/primitive-audio-source.png");
        embedded_asset!(app, "assets/icons/primitive-empty.png");
        app.init_resource::<EntityIcons>();
        entity_icons::register_builtin_entity_icons(app);

        time_controls::add_time_controls(app);
        app.init_resource::<InspectorSources>()
            .init_resource::<InspectorPanels>()
            .init_resource::<InspectorSelection>()
            .init_resource::<InspectorMode>()
            .init_resource::<TreeRowIndex>()
            .init_resource::<EntityTreeSync>()
            .init_resource::<EntityTreeFilter>()
            .init_resource::<EntityTreeFilterState>()
            .init_resource::<TreeReveal>()
            .init_resource::<ResourceListSync>()
            .init_resource::<ResourceListFilter>()
            .init_resource::<details_panel::DetailsFilter>()
            .init_resource::<details_panel::AppliedDetailsFilter>()
            .init_resource::<DetailsIndex>()
            .init_resource::<DetailsCollapsed>()
            .init_resource::<DetailsColumnSplits>()
            .init_resource::<DetailsPanelSync>()
            .init_resource::<TickLog>()
            .add_message::<PointerHits>()
            .add_message::<PointerInput>()
            .add_observer(apply_field_edit)
            .add_observer(operation_menu::show_operation_context_menu)
            .add_systems(
                First,
                record_tick_time
                    .after(TimeSystems)
                    .after(MessageUpdateSystems),
            )
            .add_systems(
                PreUpdate,
                inspector_shown
                    .pipe(pick_for_inspector)
                    .after(bevy_input::InputSystems)
                    .after(bevy_picking::hover::generate_hovermap)
                    .before(bevy_picking::hover::update_interactions),
            )
            .add_systems(
                PostUpdate,
                (
                    (
                        entity_tree_visible.pipe(sync_when_shown::<InspectorTreeView>),
                        (sync_entity_tree, reveal_in_tree)
                            .chain()
                            .run_if(entity_tree_visible),
                    )
                        .chain(),
                    (
                        resource_list_visible.pipe(sync_when_shown::<InspectorResourceList>),
                        sync_resource_list.run_if(resource_list_visible),
                    )
                        .chain(),
                    show_selection_in_lists.run_if(
                        resource_changed::<InspectorSelection>
                            .or_eager(any_match_filter::<Added<InspectorResourceRow>>)
                            .or_eager(any_match_filter::<Added<InspectorEntityRow>>),
                    ),
                    (
                        details_panel_visible.pipe(sync_when_shown::<InspectorDetailsBody>),
                        store_column_splits,
                        sync_details_panel.run_if(details_panel_visible),
                    )
                        .chain(),
                )
                    .chain()
                    .ambiguous_with_all()
                    .after(DockSystems::Panels)
                    .before(UiSystems::Prepare)
                    .before(UiSystems::Stack)
                    .before(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(
                PostUpdate,
                (
                    sync_entity_tree_filter_input,
                    sync_resource_filter_input,
                    details_panel::sync_details_filter_input,
                )
                    .chain()
                    .before(EditableTextSystems)
                    .before(UiSystems::Prepare),
            )
            .add_systems(
                PostUpdate,
                operation_menu::place_submenu_item_tooltips.after(UiSystems::PostLayout),
            )
            .add_systems(
                PostUpdate,
                operation_tooltip::sync_operation_tooltip_content
                    .after(RunOperationSystems)
                    .before(UiSystems::Prepare),
            )
            .add_systems(
                PostUpdate,
                operation_menu::sync_operation_shortcuts
                    .in_set(FeathersSystems)
                    .before(bevy_text::detect_text_needs_rerender),
            )
            .add_systems(
                PostUpdate,
                update_tree_guides
                    .run_if(entity_tree_visible)
                    .in_set(UiSystems::Content)
                    .after(FeathersSystems)
                    .after(column_split::update_column_splits),
            );

        #[cfg(feature = "remote")]
        app.init_resource::<remote::RemoteConnections>()
            .init_resource::<remote::RemoteSnapshots>()
            .init_resource::<remote::RemoteWorlds>()
            .init_resource::<remote::stepping::RemoteStepping>()
            .init_resource::<remote::stepping::SteppingStatus>()
            .add_systems(
                PostUpdate,
                (
                    remote::sync_remote_sources,
                    remote::poll_remote_connections,
                    remote::stepping::poll_remote_stepping,
                    remote::sync_remote_worlds,
                )
                    .chain()
                    .ambiguous_with_all()
                    .after(DockSystems::Panels)
                    .before(sync_entity_tree)
                    .before(sync_details_panel)
                    .before(UiSystems::Prepare)
                    .before(UiSystems::Stack)
                    .before(VisibilitySystems::VisibilityPropagate),
            )
            .add_systems(
                PostUpdate,
                (
                    connection_panel::init_address_input,
                    (
                        connection_panel::sync_connection_status,
                        remote::stepping::sync_stepping_controls
                            .after(remote::stepping::poll_remote_stepping),
                    )
                        .chain()
                        .after(DockSystems::Titles)
                        .after(presentation::sync_presentation_captions),
                )
                    .after(remote::poll_remote_connections)
                    // These conflict on `EditableText` and should be disjoint, but squashing
                    // the ambiguity is good.
                    .after(sync_resource_filter_input)
                    .after(details_panel::sync_details_filter_input)
                    .before(UiSystems::Prepare),
            );
    }
}

#[cfg(test)]
pub(crate) fn inspector_test_app() -> App {
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{AssetApp, AssetPlugin};
    use bevy_feathers::{
        controls::{Dimensionless, UnitsRegistry},
        theme::UiTheme,
    };

    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
    ))
    .init_asset::<bevy_image::Image>()
    .init_asset::<bevy_text::Font>()
    .init_resource::<UiTheme>()
    .init_resource::<bevy_input_focus::InputFocus>();
    let mut units = UnitsRegistry::default();
    units.insert(&Dimensionless);
    app.insert_resource(units);
    app
}
