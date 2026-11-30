//! A hidden inspector that opens over any app when a key is pressed.
//!
//! [`InspectorOverlayPlugin`] is part of `DefaultPlugins` when the `inspector` cargo feature is
//! enabled, so the app needs no code of its own. Its panels are not spawned until they are first
//! shown, and they render through the app's default UI camera, so a camera with a viewport limits
//! them to that viewport.
//!
//! The panels are tabs of a dock that fills the window, with the entity tree and the resource list
//! on the left and the details on the right. The group between them has no tabs and shows the
//! app, and the pointer reaches the app or picks for the inspector there, depending on the
//! [`InspectorMode`]. Tabs can be dragged between groups or to the edge of one, and a draggable
//! toolbar switches the mode and holds the [`time_controls`]. The toolbar's controls run editor
//! actions, and the key runs [`ToggleInspectorOverlay`].
//!
//! The overlay shows the panels in [`InspectorPanels`]. The inspector registers its own panels
//! there, and an app or another crate adds one with
//! [`register_inspector_panel`](InspectorPanelAppExt::register_inspector_panel). A panel
//! registered while the overlay exists is added as the last tab of the group that holds the
//! panels with the same [`InspectorPanelPlacement`], or in a new group if there is none. A panel
//! registered again has its open tab rebuilt with the new title and content.
//!
//! The toolbar's Panel menu lists the registered panels and runs [`TogglePanel`] on them. The
//! [`OpenPanel`], [`ClosePanel`] and [`TogglePanel`] actions trigger [`OpenInspectorPanel`] and
//! [`CloseInspectorPanel`], which open and close panels. [`InspectorPanels`] keeps which panels
//! are closed, and a closed panel stays closed until it is opened again, even when it is
//! registered again.

use accesskit::Role;
use bevy_a11y::AccessibilityNode;
use bevy_app::{App, Plugin, PostUpdate, PreUpdate, Update};
use bevy_camera::visibility::{Visibility, VisibilitySystems};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Ref},
    component::Component,
    entity::Entity,
    event::Event,
    hierarchy::{ChildOf, Children},
    name::Name,
    observer::On,
    query::{Added, Changed, Has, With, Without},
    resource::Resource,
    schedule::{common_conditions::resource_changed, IntoScheduleConfigs},
    system::{Commands, In, Query, Res, ResMut},
    template::template,
};
use bevy_editor_actions::{
    ActionArgs, ActionResult, EditorActionsAppExt, EditorActionsCommandsExt, RunAction,
};
use bevy_feathers::{
    constants::icons,
    controls::{
        ButtonVariant, FeathersButton, FeathersDock, FeathersMenu, FeathersMenuButton,
        FeathersMenuItem, FeathersMenuPopup,
    },
    dark_theme::create_dark_theme,
    display::{caption, icon},
    rounded_corners::RoundedCorners,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor, UiTheme},
    tokens, FeathersPlugins,
};
use bevy_input::{keyboard::KeyCode, ButtonInput, InputSystems};
use bevy_input_focus::InputFocus;
use bevy_log::warn;
use bevy_math::Rot2;
use bevy_picking::{cursor::EntityCursor, Pickable};
use bevy_scene::prelude::*;
use bevy_ui::{
    percent, px, AlignItems, BackgroundColor, BorderRadius, Checkable, Checked, DefaultUiCamera,
    Display, FlexDirection, FlexWrap, GlobalZIndex, Node, PositionType, UiRect, UiTransform,
};
use bevy_ui_widgets::{
    dock_self_update, Dialog, DialogDragHandle, DockEdge, DockError, DockLeaf, DockNode,
    DockNodeBinding, DockNodeId, DockPanelContent, DockPanelTitle, DockSystems, DockTree,
    DragOverlayRoot, MenuAction, MenuEvent, SplitPane, TabList,
};
use bevy_window::SystemCursorIcon;

use crate::{
    actions::{ClosePanel, OpenPanel, SetInspectorMode, ToggleInspectorOverlay, TogglePanel},
    details_panel::{details_body, DetailsCollapsed},
    entity_tree::{entity_tree_body, InspectorUi},
    resource_list::resource_list_body,
    time_controls::time_controls,
    InspectorMode, InspectorPlugin,
};

/// Adds the inspector to an app as an overlay, hidden until [`toggle_key`](Self::toggle_key) is
/// pressed.
///
/// The inspector only walks the world while a view of it is showing. The plugin registers the
/// [`ToggleInspectorOverlay`], [`OpenPanel`], [`ClosePanel`] and [`TogglePanel`] actions.
pub struct InspectorOverlayPlugin {
    /// The key that shows and hides the overlay.
    pub toggle_key: KeyCode,
}

impl Default for InspectorOverlayPlugin {
    fn default() -> Self {
        Self {
            toggle_key: KeyCode::F12,
        }
    }
}

impl Plugin for InspectorOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((FeathersPlugins, InspectorPlugin))
            .insert_resource(InspectorOverlayKey(self.toggle_key))
            .add_systems(
                PreUpdate,
                toggle_inspector_overlay
                    .after(InputSystems)
                    .before(bevy_picking::hover::generate_hovermap),
            )
            .add_systems(Update, sync_mode_toggles)
            .add_observer(open_inspector_panel)
            .add_observer(close_inspector_panel)
            .add_systems(
                PostUpdate,
                follow_inspector_panels
                    .run_if(resource_changed::<InspectorPanels>)
                    .before(DockSystems::Structure),
            )
            .add_systems(
                PostUpdate,
                (build_overlay_panels, see_through_empty_groups).in_set(DockSystems::Panels),
            )
            .add_systems(
                PostUpdate,
                (build_panel_menu, sync_panel_menu)
                    .chain()
                    .after(follow_inspector_panels)
                    .before(VisibilitySystems::VisibilityPropagate),
            );
        register_overlay_actions(app);
        app.world_mut()
            .resource_mut::<DetailsCollapsed>()
            .by_default = true;
    }
}

fn register_overlay_actions(app: &mut App) {
    app.register_editor_action::<ToggleInspectorOverlay>()
        .register_editor_action::<OpenPanel>()
        .register_editor_action::<ClosePanel>()
        .register_editor_action::<TogglePanel>();
}

#[derive(Resource)]
struct InspectorOverlayKey(KeyCode);

const OVERLAY_Z: i32 = 40;

/// Marker for the root entity of the inspector overlay.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct InspectorOverlay;

#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct OverlayDock;

/// The group of the overlay dock a panel joins when the dock is first built.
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
    fn share_of_center(self) -> f32 {
        match self {
            InspectorPanelPlacement::Left | InspectorPanelPlacement::Bottom => 1.0 / 3.0,
            InspectorPanelPlacement::Right => 1.3 / 3.0,
        }
    }
}

/// A panel the inspector overlay shows as a dock tab.
pub struct InspectorPanel {
    title: String,
    placement: InspectorPanelPlacement,
    scene: Box<dyn Fn() -> Box<dyn Scene> + Send + Sync>,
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
        }
    }

    /// The title shown on the panel's tab.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// The group the panel joins when the overlay dock is built.
    pub fn placement(&self) -> InspectorPanelPlacement {
        self.placement
    }

    /// Builds the panel's content, which is spawned as the only child of the tab's content.
    pub fn scene(&self) -> Box<dyn Scene> {
        (self.scene)()
    }
}

struct RegisteredPanel {
    key: String,
    panel: InspectorPanel,
    revision: u64,
}

/// The panels of the inspector overlay by dock panel key, in registration order.
///
/// The inspector's own panels come first, and registration order is the order of tabs in a group.
/// It also keeps the keys of closed panels, which the overlay leaves out of its dock.
#[derive(Resource)]
pub struct InspectorPanels {
    panels: Vec<RegisteredPanel>,
    next_revision: u64,
    closed: Vec<String>,
}

impl Default for InspectorPanels {
    fn default() -> Self {
        let mut panels = Self {
            panels: Vec::new(),
            next_revision: 0,
            closed: Vec::new(),
        };
        panels
            .register(
                Self::ENTITIES,
                InspectorPanel::new("Entities", InspectorPanelPlacement::Left, entity_tree_body),
            )
            .register(
                Self::RESOURCES,
                InspectorPanel::new(
                    "Resources",
                    InspectorPanelPlacement::Left,
                    resource_list_body,
                ),
            )
            .register(
                Self::DETAILS,
                InspectorPanel::new("Details", InspectorPanelPlacement::Right, details_body),
            );
        panels
    }
}

impl InspectorPanels {
    /// The key of the entity tree panel.
    pub const ENTITIES: &'static str = "inspector.entities";
    /// The key of the resource list panel.
    pub const RESOURCES: &'static str = "inspector.resources";
    /// The key of the details panel.
    pub const DETAILS: &'static str = "inspector.details";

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

    fn is_closed(&self, key: &str) -> bool {
        self.closed.iter().any(|closed| closed == key)
    }

    fn registered(&self, key: &str) -> Option<&RegisteredPanel> {
        self.panels.iter().find(|registered| registered.key == key)
    }
}

/// Registers panels for the inspector overlay on an [`App`].
pub trait InspectorPanelAppExt {
    /// Registers a panel in [`InspectorPanels`], whether or not [`InspectorPlugin`] has been added.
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

/// Opens the panel under `key` in the inspector overlay and makes it the active tab of its group.
///
/// A closed panel joins its [`InspectorPanelPlacement`] group as a new tab, and a closed key with
/// no registration joins the bottom group. Before the overlay is first shown, this only marks the
/// panel open in [`InspectorPanels`], and the dock is built with it. A hidden overlay's dock
/// changes right away.
#[derive(Event, Clone, Debug)]
pub struct OpenInspectorPanel {
    /// The key the panel is registered under.
    pub key: String,
}

impl OpenInspectorPanel {
    /// Creates the event for the panel under `key`.
    pub fn new(key: impl Into<String>) -> Self {
        Self { key: key.into() }
    }
}

/// Closes the panel under `key` in the inspector overlay, which stays closed until it is opened
/// again, even if it is registered again.
///
/// Before the overlay is first shown, this only marks the panel closed in [`InspectorPanels`], and
/// the dock is built without it. A hidden overlay's dock loses the tab right away.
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
    entries: Vec<(String, String)>,
}

#[derive(Component, Clone, Default)]
struct PanelMenuItem(String);

#[derive(Component, Clone, Default)]
struct PanelMenuCheck(String);

#[derive(Component, Clone)]
struct SeeThroughGroup {
    background: Option<ThemeBackgroundColor>,
    strip_display: Display,
}

#[derive(Component, Clone, Copy, Debug, Default)]
struct ModeToggle(InspectorMode);

fn toggle_inspector_overlay(
    key: Res<InspectorOverlayKey>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
    mut commands: Commands,
) {
    if keys.is_some_and(|keys| keys.just_pressed(key.0)) {
        commands.run_editor_action::<ToggleInspectorOverlay>();
    }
}

pub(crate) fn toggle_overlay(
    In(_): In<ActionArgs>,
    mut overlays: Query<(Entity, &mut Visibility), With<InspectorOverlay>>,
    menus: Query<(Entity, &Visibility), (With<PanelMenu>, Without<InspectorOverlay>)>,
    parents: Query<&ChildOf>,
    focus: Option<ResMut<InputFocus>>,
    mut theme: ResMut<UiTheme>,
    ui_camera: DefaultUiCamera,
    mut commands: Commands,
) -> ActionResult {
    if let Ok((overlay, mut visibility)) = overlays.single_mut() {
        if *visibility == Visibility::Hidden {
            *visibility = Visibility::Inherited;
            return ActionResult::Finished;
        }
        *visibility = Visibility::Hidden;
        for (menu, visibility) in &menus {
            if *visibility != Visibility::Hidden {
                commands.trigger(MenuEvent {
                    source: menu,
                    action: MenuAction::CloseAll,
                });
            }
        }
        if let Some(mut focus) = focus
            && focus.get().is_some_and(|focused| {
                focused == overlay || parents.iter_ancestors(focused).any(|e| e == overlay)
            })
        {
            focus.clear();
        }
        return ActionResult::Finished;
    }
    if theme.0.token_assignments.is_empty() {
        theme.0 = create_dark_theme();
    }
    if ui_camera.get().is_none() {
        warn!("The inspector overlay renders through the default UI camera, but there is none.");
    }
    commands.spawn_scene(overlay_scene());
    ActionResult::Finished
}

fn sync_mode_toggles(
    mode: Res<InspectorMode>,
    mut toggles: Query<(&ModeToggle, &mut ButtonVariant)>,
) {
    for (toggle, mut variant) in &mut toggles {
        variant.set_if_neq(ButtonVariant::selected(toggle.0 == *mode));
    }
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
struct BuiltPanel(Option<u64>);

fn build_overlay_panels(
    contents: Query<(Entity, Ref<DockPanelContent>, Option<&BuiltPanel>)>,
    docks: Query<(), With<OverlayDock>>,
    panels: Res<InspectorPanels>,
    mut commands: Commands,
) {
    for (content, panel, built) in &contents {
        if !(panel.is_added() || panels.is_changed()) || !docks.contains(panel.dock) {
            continue;
        }
        let key = panel.panel.as_str();
        let registered = panels.registered(key);
        let revision = BuiltPanel(registered.map(|registered| registered.revision));
        if built == Some(&revision) {
            continue;
        }
        let mut content = commands.entity(content);
        if built.is_some() {
            content.despawn_related::<Children>();
        }
        content.insert(revision);
        let Some(registered) = registered else {
            content.insert(DockPanelTitle::new(key));
            continue;
        };
        let body = registered.panel.scene();
        content
            .insert(DockPanelTitle::new(registered.panel.title()))
            .apply_scene(bsn! {
                Children [
                    @{body}
                    Node { flex_grow: 1.0, min_width: px(0) }
                ]
            });
    }
}

fn follow_inspector_panels(
    panels: Res<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<OverlayDock>>,
) -> bevy_ecs::error::Result {
    for mut tree in &mut docks {
        for key in &panels.closed {
            remove_tabs(&mut tree, key)?;
        }
        let Some(center) = center_group(&tree) else {
            continue;
        };
        for (key, panel) in panels.iter() {
            if !panels.is_closed(key) && tree.find_panel(key).is_none() {
                add_panel(&mut tree, &panels, center, key, panel.placement())?;
            }
        }
    }
    Ok(())
}

fn center_group(tree: &DockTree) -> Option<DockNodeId> {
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

fn open_inspector_panel(
    open: On<OpenInspectorPanel>,
    mut panels: ResMut<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<OverlayDock>>,
) -> bevy_ecs::error::Result {
    let key = open.key.as_str();
    let was_closed = panels.is_closed(key);
    if was_closed {
        panels.closed.retain(|closed| closed != key);
    }
    let placement = panels
        .get(key)
        .map(InspectorPanel::placement)
        .or(was_closed.then_some(InspectorPanelPlacement::Bottom));
    for mut tree in &mut docks {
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

fn close_inspector_panel(
    close: On<CloseInspectorPanel>,
    mut panels: ResMut<InspectorPanels>,
    mut docks: Query<&mut DockTree, With<OverlayDock>>,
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
    commands.trigger(OpenInspectorPanel::new(key));
    ActionResult::Finished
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

fn panel_menu_entries<'a>(
    panels: &InspectorPanels,
    trees: impl Iterator<Item = &'a DockTree>,
) -> Vec<(String, String)> {
    let mut unregistered: Vec<String> = trees
        .flat_map(|tree| tree.tabs().map(|(_, tab)| tab.panel.as_str().to_owned()))
        .chain(panels.closed.iter().cloned())
        .filter(|key| panels.get(key).is_none())
        .collect();
    unregistered.sort_unstable();
    unregistered.dedup();
    panels
        .iter()
        .map(|(key, panel)| (key.to_owned(), panel.title().to_owned()))
        .chain(unregistered.into_iter().map(|key| (key.clone(), key)))
        .collect()
}

fn build_panel_menu(
    panels: Res<InspectorPanels>,
    docks: Query<Ref<DockTree>, With<OverlayDock>>,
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
        let items: Vec<_> = entries
            .iter()
            .map(|(key, title)| panel_menu_item(key.clone(), title.clone()))
            .collect();
        built.entries = entries;
        commands
            .entity(menu)
            .despawn_related::<Children>()
            .apply_scene(bsn! { Children [ {items} ] });
    }
}

fn sync_panel_menu(
    panels: Res<InspectorPanels>,
    added: Query<(), Added<PanelMenuItem>>,
    items: Query<(Entity, &PanelMenuItem, Has<Checked>)>,
    mut checks: Query<(&PanelMenuCheck, &mut Visibility)>,
    mut commands: Commands,
) {
    if !panels.is_changed() && added.is_empty() {
        return;
    }
    for (item, PanelMenuItem(key), checked) in &items {
        match (panels.is_closed(key), checked) {
            (false, false) => {
                commands.entity(item).insert(Checked);
            }
            (true, true) => {
                commands.entity(item).remove::<Checked>();
            }
            _ => {}
        }
    }
    for (PanelMenuCheck(key), mut visibility) in &mut checks {
        visibility.set_if_neq(if panels.is_closed(key) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
}

fn panel_menu_item(key: String, title: String) -> impl Scene {
    let check = key.clone();
    let toggle = RunAction::new::<TogglePanel>().with_args(TogglePanel::args(key.clone()));
    bsn! {
        @FeathersMenuItem {
            @caption: bsn_list! {
                Node {
                    width: px(12),
                    height: px(12),
                    flex_shrink: 0.0,
                    margin: UiRect::right(px(6)),
                }
                Children [
                    Node {
                        position_type: PositionType::Absolute,
                        left: px(3),
                        top: px(0),
                        width: px(5),
                        height: px(9),
                        border: UiRect {
                            bottom: px(2),
                            right: px(2),
                        },
                    }
                    UiTransform::from_rotation(Rot2::FRAC_PI_4)
                    ThemeBorderColor(tokens::CHECKBOX_MARK)
                    PanelMenuCheck({check})
                    Visibility::Hidden
                ]
                --
                @caption(title)
            }
        }
        AccessibilityNode({accesskit::Node::new(Role::MenuItemCheckBox)})
        Checkable
        PanelMenuItem({key})
        toggle
    }
}

fn see_through_empty_groups(
    docks: Query<(Entity, &DockTree), (With<OverlayDock>, Changed<DockTree>)>,
    groups: Query<(
        Entity,
        &DockNodeBinding,
        Has<SplitPane>,
        Option<&Children>,
        Option<&ThemeBackgroundColor>,
        Option<&SeeThroughGroup>,
    )>,
    tab_lists: Query<(), With<TabList>>,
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

fn overlay_dock_tree(panels: &InspectorPanels) -> Result<DockTree, DockError> {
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

fn add_panel(
    tree: &mut DockTree,
    panels: &InspectorPanels,
    center: DockNodeId,
    key: &str,
    placement: InspectorPanelPlacement,
) -> Result<(), DockError> {
    let group = tree
        .tabs()
        .find(|(_, tab)| {
            panels
                .get(tab.panel.as_str())
                .is_some_and(|panel| panel.placement() == placement)
        })
        .map(|(leaf, _)| leaf);
    if let Some(group) = group {
        let active = tree.leaf(group).and_then(DockLeaf::active);
        tree.add_tab(group, key)?;
        if let Some(active) = active {
            tree.set_active(group, active)?;
        }
        return Ok(());
    }
    let (target, edge) = match placement {
        InspectorPanelPlacement::Left => (tree.root(), DockEdge::Left),
        InspectorPanelPlacement::Right => (tree.root(), DockEdge::Right),
        InspectorPanelPlacement::Bottom => (center, DockEdge::Bottom),
    };
    let (group, _) = tree.split(target, edge, key)?;
    if let Some((split, sizes)) = new_group_sizes(tree, group, center, placement) {
        tree.set_sizes(split, &sizes).ok();
    }
    Ok(())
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

fn overlay_scene() -> impl Scene {
    bsn! {
        InspectorOverlay
        InspectorUi
        Name::new("Inspector")
        GlobalZIndex(OVERLAY_Z)
        Node {
            position_type: PositionType::Absolute,
            width: percent(100),
            height: percent(100),
        }
        DragOverlayRoot
        Pickable::IGNORE
        Children [
            OverlayDock
            FeathersDock
            template(|context| Ok(overlay_dock_tree(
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
            --
            @toolbar()
        ]
    }
}

fn toolbar() -> impl Scene {
    let edit =
        RunAction::new::<SetInspectorMode>().with_args(SetInspectorMode::args(InspectorMode::Edit));
    let preview = RunAction::new::<SetInspectorMode>()
        .with_args(SetInspectorMode::args(InspectorMode::Preview));
    bsn! {
        Dialog
        Node {
            position_type: PositionType::Absolute,
            left: percent(20),
            top: px(8),
            max_width: percent(78),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_items: AlignItems::Center,
            column_gap: px(6),
            row_gap: px(3),
            padding: UiRect::all(px(3)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(4)),
        }
        ThemeBackgroundColor(tokens::DIALOG_BG)
        ThemeBorderColor(tokens::DIALOG_BORDER)
        InheritableThemeTextColor(tokens::DIALOG_TEXT)
        Children [
            Node {
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(1),
            }
            Children [
                @FeathersButton {
                    @caption: bsn! { @caption("Edit") },
                    @corners: RoundedCorners::Left,
                }
                ModeToggle(InspectorMode::Edit)
                edit
                --
                @FeathersButton {
                    @caption: bsn! { @caption("Preview") },
                    @corners: RoundedCorners::Right,
                }
                ModeToggle(InspectorMode::Preview)
                preview
            ]
            --
            @time_controls()
            --
            @FeathersMenu
            Children [
                @FeathersMenuButton {
                    @caption: bsn! { @caption("Panel") },
                }
                --
                @FeathersMenuPopup
                PanelMenu
            ]
            --
            DialogDragHandle
            EntityCursor::System(SystemCursorIcon::Grab)
            Node {
                align_items: AlignItems::Center,
            }
            Children [
                @icon(icons::GRIP_VERTICAL)
            ]
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        details_panel_visible,
        entity_tree::{EntityTreeSync, InspectorEntityRow, InspectorHeaderRow, InspectorTreeView},
        entity_tree_visible,
        resource_list::{InspectorResourceList, InspectorResourceRow, ResourceListSync},
        resource_list_visible, InspectableEntity, InspectorSelection, InspectorSource,
    };
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{AssetApp, AssetPlugin};
    use bevy_camera::visibility::InheritedVisibility;
    use bevy_ecs::{
        entity::Entity, hierarchy::ChildOf, name::Name, prelude::*, system::RunSystemOnce,
    };
    use bevy_editor_actions::{ActionError, EditorAction, EditorActions, EditorActionsWorldExt};
    use bevy_feathers::{
        controls::{
            Dimensionless, FeathersDockPlugin, FeathersTabsPlugin, SplitPanePlugin, UnitsRegistry,
        },
        theme::UiTheme,
        FeathersSystems,
    };
    use bevy_input::{
        keyboard::{Key, KeyboardInput},
        ButtonState,
    };
    use bevy_input_focus::{tab_navigation::NavAction, FocusedInput, InputFocusVisible};
    use bevy_ui::UiSystems;
    use bevy_ui_widgets::{
        Activate, DockChange, DockEdit, DockNodeId, DockPlugin, MenuFocusState, MenuFocusSystem,
        MenuPlugin, SelectedTreeItem, TabPlugin, ValueChange,
    };

    const ENTITIES: &str = InspectorPanels::ENTITIES;
    const RESOURCES: &str = InspectorPanels::RESOURCES;
    const DETAILS: &str = InspectorPanels::DETAILS;

    fn test_app() -> App {
        test_app_with(|_| {})
    }

    fn test_app_with(before_plugins: impl FnOnce(&mut App)) -> App {
        let mut app = App::new();
        before_plugins(&mut app);
        app.add_plugins((
            TaskPoolPlugin::default(),
            bevy_time::TimePlugin,
            AssetPlugin::default(),
            bevy_scene::ScenePlugin,
            TabPlugin,
            DockPlugin,
            FeathersTabsPlugin,
            SplitPanePlugin,
            FeathersDockPlugin,
            MenuPlugin,
            InspectorPlugin,
        ));
        app.init_asset::<bevy_image::Image>();
        app.init_asset::<bevy_text::Font>();
        app.init_resource::<UiTheme>();
        app.init_resource::<ButtonInput<KeyCode>>();
        let mut units = UnitsRegistry::default();
        units.insert(&Dimensionless);
        app.insert_resource(units);
        app.init_resource::<InputFocus>();
        app.init_resource::<InputFocusVisible>();
        app.insert_resource(InspectorOverlayKey(KeyCode::F12));
        app.add_systems(
            Update,
            (toggle_inspector_overlay, sync_mode_toggles).chain(),
        );
        app.add_systems(
            PostUpdate,
            follow_inspector_panels
                .run_if(resource_changed::<InspectorPanels>)
                .before(DockSystems::Structure),
        );
        app.add_systems(
            PostUpdate,
            (build_overlay_panels, see_through_empty_groups).in_set(DockSystems::Panels),
        );
        app.add_observer(open_inspector_panel)
            .add_observer(close_inspector_panel)
            .add_systems(
                PostUpdate,
                (build_panel_menu, sync_panel_menu)
                    .chain()
                    .after(follow_inspector_panels),
            )
            .add_systems(
                PostUpdate,
                inherit_visibility
                    .after(sync_panel_menu)
                    .before(MenuFocusSystem),
            );
        app.configure_sets(PostUpdate, (UiSystems::Prepare, UiSystems::Content).chain());
        app.configure_sets(PostUpdate, FeathersSystems.in_set(UiSystems::Content));
        register_overlay_actions(&mut app);
        app
    }

    fn inherit_visibility(
        roots: Query<Entity, Without<ChildOf>>,
        children: Query<&Children>,
        mut nodes: Query<(Option<&Visibility>, &mut InheritedVisibility)>,
    ) {
        fn visit(
            entity: Entity,
            parent_visible: bool,
            children: &Query<&Children>,
            nodes: &mut Query<(Option<&Visibility>, &mut InheritedVisibility)>,
        ) {
            let mut visible = parent_visible;
            if let Ok((visibility, mut inherited)) = nodes.get_mut(entity) {
                visible = match visibility {
                    Some(Visibility::Hidden) => false,
                    Some(Visibility::Visible) => true,
                    _ => parent_visible,
                };
                inherited.set_if_neq(if visible {
                    InheritedVisibility::VISIBLE
                } else {
                    InheritedVisibility::HIDDEN
                });
            }
            for &child in children.get(entity).into_iter().flatten() {
                visit(child, visible, children, nodes);
            }
        }
        for root in &roots {
            visit(root, true, &children, &mut nodes);
        }
    }

    fn press(app: &mut App) {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::F12);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(KeyCode::F12);
        keys.clear();
    }

    fn overlays(app: &mut App) -> Vec<Entity> {
        let world = app.world_mut();
        world
            .query_filtered::<Entity, With<InspectorOverlay>>()
            .iter(world)
            .collect()
    }

    fn row_count(app: &mut App, source: Entity) -> usize {
        let world = app.world_mut();
        world
            .query::<&InspectorEntityRow>()
            .iter(world)
            .filter(|row| row.inspected == source)
            .count()
    }

    fn shows(app: &mut App, panel: &str) -> bool {
        let world = app.world_mut();
        match panel {
            ENTITIES => world.run_system_once(entity_tree_visible),
            RESOURCES => world.run_system_once(resource_list_visible),
            DETAILS => world.run_system_once(details_panel_visible),
            _ => unreachable!(),
        }
        .unwrap()
    }

    fn dock_tree(app: &mut App) -> DockTree {
        let dock = single::<With<OverlayDock>>(app);
        app.world().get::<DockTree>(dock).unwrap().clone()
    }

    fn edit_dock(app: &mut App, edit: DockEdit) {
        let dock = single::<With<OverlayDock>>(app);
        app.world_mut().trigger(DockChange {
            dock,
            edit,
            is_final: true,
        });
        app.update();
    }

    fn activate(app: &mut App, panel: &str) {
        let (leaf, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(app, DockEdit::Activate { leaf, tab });
    }

    fn group(app: &mut App, node: DockNodeId) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &DockNodeBinding)>()
            .iter(world)
            .find(|(_, binding)| binding.node == node)
            .unwrap()
            .0
    }

    fn see_through(app: &mut App, group: Entity) -> bool {
        let world = app.world();
        let ignores = |entity: Entity| world.get::<Pickable>(entity) == Some(&Pickable::IGNORE);
        let children = world.get::<Children>(group).unwrap();
        ignores(group)
            && world.get::<BackgroundColor>(group).is_none()
            && children.iter().all(|child| {
                if world.get::<TabList>(child).is_some() {
                    world.get::<Node>(child).unwrap().display == Display::None
                } else {
                    ignores(child)
                }
            })
    }

    #[test]
    fn nothing_is_spawned_until_the_key_is_pressed() {
        let mut app = test_app();
        app.update();
        app.update();
        assert!(overlays(&mut app).is_empty());
        assert!(!shows(&mut app, ENTITIES));
        assert!(app
            .world()
            .resource::<UiTheme>()
            .0
            .token_assignments
            .is_empty());
    }

    #[test]
    fn the_key_shows_and_hides_the_overlay() {
        let mut app = test_app();
        press(&mut app);
        let overlay = overlays(&mut app)[0];
        assert!(!app
            .world()
            .resource::<UiTheme>()
            .0
            .token_assignments
            .is_empty());
        assert!(shows(&mut app, ENTITIES));

        press(&mut app);
        assert_eq!(overlays(&mut app), [overlay]);
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Hidden)
        );
        assert!(!shows(&mut app, ENTITIES));

        press(&mut app);
        assert_eq!(overlays(&mut app), [overlay]);
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Inherited)
        );
    }

    #[test]
    fn the_dock_opens_with_the_world_views_left_an_empty_center_and_the_details_right() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let groups: Vec<(Vec<&str>, Option<&str>)> = root
            .children()
            .iter()
            .map(|child| {
                let leaf = tree.leaf(child.node).unwrap();
                (
                    leaf.tabs().iter().map(|tab| tab.panel.as_str()).collect(),
                    leaf.active_tab().map(|tab| tab.panel.as_str()),
                )
            })
            .collect();
        let entities = ENTITIES;
        let details = DETAILS;
        assert_eq!(
            groups,
            [
                (vec![entities, RESOURCES], Some(entities)),
                (vec![], None),
                (vec![details], Some(details)),
            ]
        );
        assert!(tree.leaf(root.children()[1].node).unwrap().is_persistent());
        assert_eq!(tree.leaves().count(), 3);
        let sizes: Vec<f32> = root.children().iter().map(|child| child.size).collect();
        let ratios = [sizes[1] / sizes[0], sizes[2] / sizes[0]];
        assert!((ratios[0] - 3.0).abs() < 1e-4 && (ratios[1] - 1.3).abs() < 1e-4);

        let world = app.world_mut();
        let titles: Vec<(String, String)> = world
            .query::<(&DockPanelContent, &DockPanelTitle)>()
            .iter(world)
            .map(|(content, title)| (content.panel.as_str().into(), title.0.clone()))
            .collect();
        assert_eq!(titles.len(), 3);
        for (key, title) in titles {
            let panels = app.world().resource::<InspectorPanels>();
            assert_eq!(panels.get(&key).unwrap().title(), title);
        }
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn rows_are_current_on_the_frame_the_overlay_opens() {
        let mut app = test_app();
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);
        press(&mut app);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    #[test]
    fn the_tree_keeps_syncing_while_virtual_time_is_paused() {
        use bevy_time::{Time, TimeUpdateStrategy, Virtual};

        let mut app = test_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(100),
        ));
        press(&mut app);
        app.world_mut().resource_mut::<Time<Virtual>>().pause();
        app.update();
        let late = app.world_mut().spawn(Name::new("Late")).id();
        for _ in 0..5 {
            app.update();
        }
        assert_eq!(row_count(&mut app, late), 1);
    }

    #[test]
    fn hidden_overlay_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        press(&mut app);
        let subject = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);
        press(&mut app);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    fn click(app: &mut App, button: Entity) {
        app.world_mut().trigger(Activate { entity: button });
        app.update();
    }

    #[test]
    fn dock_tabs_switch_between_the_entity_tree_and_the_resource_list() {
        let mut app = test_app();
        press(&mut app);
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));

        activate(&mut app, RESOURCES);
        assert!(!shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        let world = app.world_mut();
        assert!(world
            .query::<&InspectorResourceRow>()
            .iter(world)
            .next()
            .is_some());

        activate(&mut app, ENTITIES);
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
    }

    #[test]
    fn an_inactive_entities_tab_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        let subject = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(row_count(&mut app, subject), 0);

        activate(&mut app, ENTITIES);
        assert_eq!(row_count(&mut app, subject), 1);
    }

    #[test]
    fn a_tab_moved_to_another_group_keeps_its_content_working() {
        let mut app = test_app();
        press(&mut app);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let tree = dock_tree(&mut app);
        let (right, _) = tree.find_panel(DETAILS).unwrap();
        let (_, resources) = tree.find_panel(RESOURCES).unwrap();
        edit_dock(
            &mut app,
            DockEdit::MoveTab {
                tab: resources,
                to_leaf: right,
                index: None,
            },
        );
        assert_eq!(single::<With<InspectorResourceList>>(&mut app), list);
        assert!(shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        assert!(!shows(&mut app, DETAILS));

        app.insert_resource(Marker);
        sync_resources(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(row)
        );
    }

    fn move_tab(app: &mut App, panel: &str, to_leaf: DockNodeId) {
        let (_, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(
            app,
            DockEdit::MoveTab {
                tab,
                to_leaf,
                index: None,
            },
        );
    }

    fn move_to_edge(app: &mut App, panel: &str, to_node: DockNodeId, edge: DockEdge) {
        let (_, tab) = dock_tree(app).find_panel(panel).unwrap();
        edit_dock(app, DockEdit::MoveToEdge { tab, to_node, edge });
    }

    #[test]
    fn the_center_group_stays_and_shows_the_app_while_it_has_no_tabs() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let center = tree
            .leaves()
            .find(|(_, leaf)| leaf.tabs().is_empty())
            .unwrap()
            .0;
        let (left, _) = tree.find_panel(ENTITIES).unwrap();
        let center_group = group(&mut app, center);
        let left_group = group(&mut app, left);
        let split = group(&mut app, tree.root());
        let pane_background = app
            .world()
            .get::<ThemeBackgroundColor>(left_group)
            .unwrap()
            .0
            .clone();
        assert_eq!(app.world().get::<Pickable>(split), Some(&Pickable::IGNORE));
        assert!(see_through(&mut app, center_group));
        assert!(!see_through(&mut app, left_group));

        move_tab(&mut app, DETAILS, center);
        assert!(!see_through(&mut app, center_group));
        assert_eq!(
            app.world()
                .get::<ThemeBackgroundColor>(center_group)
                .map(|background| &background.0),
            Some(&pane_background)
        );
        assert!(shows(&mut app, DETAILS));

        move_to_edge(&mut app, DETAILS, center, DockEdge::Bottom);
        let tree = dock_tree(&mut app);
        assert!(tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()));
        let column = tree.parent_of(center).unwrap();
        assert_ne!(column, tree.root());
        let column = group(&mut app, column);
        assert_eq!(app.world().get::<Pickable>(column), Some(&Pickable::IGNORE));
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        assert!(shows(&mut app, DETAILS));

        for panel in [ENTITIES, RESOURCES, DETAILS] {
            move_tab(&mut app, panel, center);
        }
        assert_eq!(dock_tree(&mut app).root(), center);
        assert_eq!(group(&mut app, center), center_group);
        let dock = single::<With<OverlayDock>>(&mut app);
        assert_eq!(
            app.world()
                .get::<ChildOf>(center_group)
                .map(ChildOf::parent),
            Some(dock)
        );
        assert!(!see_through(&mut app, center_group));
        assert!(shows(&mut app, DETAILS));

        move_to_edge(&mut app, DETAILS, center, DockEdge::Right);
        move_to_edge(&mut app, ENTITIES, center, DockEdge::Left);
        let (left, _) = dock_tree(&mut app).find_panel(ENTITIES).unwrap();
        move_tab(&mut app, RESOURCES, left);
        let tree = dock_tree(&mut app);
        assert_ne!(tree.root(), center);
        assert!(tree.leaf(center).is_some_and(|leaf| leaf.tabs().is_empty()));
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        assert!(!shows(&mut app, ENTITIES));
        assert!(shows(&mut app, RESOURCES));
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn inspector_keys_in_another_dock_are_left_alone() {
        let mut app = test_app();
        let mut tree = DockTree::new();
        let root = tree.root();
        tree.add_tab(root, ENTITIES).unwrap();
        app.world_mut().spawn((tree, Node::default()));
        press(&mut app);
        let world = app.world_mut();
        let contents: Vec<Entity> = world
            .query::<(Entity, &DockPanelContent)>()
            .iter(world)
            .filter(|(_, content)| world.get::<OverlayDock>(content.dock).is_none())
            .map(|(entity, _)| entity)
            .collect();
        assert_eq!(contents.len(), 1);
        assert!(world.get::<DockPanelTitle>(contents[0]).is_none());
        assert!(world.get::<Children>(contents[0]).is_none());
        single::<With<InspectorTreeView>>(&mut app);
    }

    #[test]
    fn selecting_a_resource_clears_the_entity_tree_highlight() {
        let mut app = test_app();
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        app.insert_resource(Marker);
        press(&mut app);
        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(subject, InspectorSource::Local));
        app.update();
        let tree = single::<With<InspectorTreeView>>(&mut app);
        assert!(app
            .world()
            .get::<SelectedTreeItem>(tree)
            .unwrap()
            .0
            .is_some());

        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, None);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(row)
        );
    }

    #[derive(Resource)]
    struct Marker;

    fn single<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> Entity {
        let world = app.world_mut();
        world.query_filtered::<Entity, F>().single(world).unwrap()
    }

    fn resource_row(app: &mut App) -> Option<Entity> {
        let world = app.world_mut();
        let id = world.component_id::<Marker>()?;
        let inspected = world.resource_entities().get(id)?;
        world
            .query::<(Entity, &InspectorResourceRow)>()
            .iter(world)
            .find_map(|(row, shown)| (shown.inspected == inspected).then_some(row))
    }

    fn sync_resources(app: &mut App) {
        app.world_mut()
            .resource_mut::<ResourceListSync>()
            .set_dirty();
        app.update();
    }

    fn select_row(app: &mut App, list: Entity, row: Entity) {
        app.world_mut().trigger(ValueChange {
            source: list,
            value: Some(row),
            is_final: true,
        });
        app.update();
    }

    #[test]
    fn a_selected_header_stays_highlighted_until_a_resource_is_selected() {
        let mut app = test_app();
        app.insert_resource(Marker);
        press(&mut app);
        let tree = single::<With<InspectorTreeView>>(&mut app);
        let header = single::<With<InspectorHeaderRow>>(&mut app);
        select_row(&mut app, tree, header);
        assert_eq!(app.world().resource::<InspectorSelection>().0, None);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(tree).unwrap().0,
            Some(header)
        );
        app.world_mut().resource_mut::<EntityTreeSync>().set_dirty();
        app.update();
        assert_eq!(
            app.world().get::<SelectedTreeItem>(tree).unwrap().0,
            Some(header)
        );

        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, None);
    }

    #[test]
    fn a_reinserted_resource_keeps_its_highlight() {
        let mut app = test_app();
        app.insert_resource(Marker);
        press(&mut app);
        activate(&mut app, RESOURCES);
        let list = single::<With<InspectorResourceList>>(&mut app);
        let row = resource_row(&mut app).unwrap();
        select_row(&mut app, list, row);

        app.world_mut().remove_resource::<Marker>();
        sync_resources(&mut app);
        assert!(resource_row(&mut app).is_none());

        app.insert_resource(Marker);
        sync_resources(&mut app);
        let respawned = resource_row(&mut app).unwrap();
        assert_ne!(respawned, row);
        assert_eq!(
            app.world().get::<SelectedTreeItem>(list).unwrap().0,
            Some(respawned)
        );
    }

    #[test]
    fn a_hidden_resource_tab_does_not_sync_and_catches_up_when_shown() {
        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        activate(&mut app, ENTITIES);
        app.insert_resource(Marker);
        sync_resources(&mut app);
        assert!(resource_row(&mut app).is_none());

        activate(&mut app, RESOURCES);
        assert!(resource_row(&mut app).is_some());
    }

    #[test]
    fn keeps_the_apps_theme() {
        let mut app = test_app();
        let mut theme = create_dark_theme();
        theme.semantic_base.clear();
        app.insert_resource(UiTheme(theme));
        press(&mut app);
        assert!(app.world().resource::<UiTheme>().0.semantic_base.is_empty());
    }

    #[test]
    fn plugin_can_be_added_more_than_once() {
        let mut app = test_app();
        app.add_plugins(InspectorPlugin);
        app.update();
    }

    #[test]
    fn a_hidden_ancestor_hides_a_panel() {
        let mut world = World::new();
        let root = world.spawn(Visibility::Hidden).id();
        let panel = world.spawn((InspectorTreeView, ChildOf(root))).id();
        assert!(!world.run_system_once(entity_tree_visible).unwrap());

        world.entity_mut(root).insert(Visibility::Inherited);
        assert!(world.run_system_once(entity_tree_visible).unwrap());

        world.entity_mut(panel).insert(Visibility::Hidden);
        assert!(!world.run_system_once(entity_tree_visible).unwrap());
    }

    fn mode_button(app: &mut App, mode: InspectorMode) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &ModeToggle)>()
            .iter(world)
            .find(|(_, toggle)| toggle.0 == mode)
            .unwrap()
            .0
    }

    #[test]
    fn the_toolbar_switches_and_shows_the_mode() {
        let mut app = test_app();
        press(&mut app);
        let edit = mode_button(&mut app, InspectorMode::Edit);
        let preview = mode_button(&mut app, InspectorMode::Preview);
        assert_eq!(
            app.world().get::<ButtonVariant>(edit),
            Some(&ButtonVariant::Primary)
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Normal)
        );

        click(&mut app, preview);
        assert_eq!(
            *app.world().resource::<InspectorMode>(),
            InspectorMode::Preview
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Primary)
        );

        *app.world_mut().resource_mut::<InspectorMode>() = InspectorMode::Edit;
        app.update();
        assert_eq!(
            app.world().get::<ButtonVariant>(edit),
            Some(&ButtonVariant::Primary)
        );
        assert_eq!(
            app.world().get::<ButtonVariant>(preview),
            Some(&ButtonVariant::Normal)
        );
    }

    #[derive(Component)]
    struct Extra;

    fn detail_sections(app: &mut App) -> usize {
        let world = app.world_mut();
        world
            .query::<&crate::details_panel::InspectorDetailsComponent>()
            .iter(world)
            .count()
    }

    #[test]
    fn the_tree_and_details_keep_syncing_while_time_is_paused() {
        use crate::time_controls::TimeControl;
        use bevy_time::{Time, TimeUpdateStrategy, Virtual};

        let mut app = test_app();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(100),
        ));
        let subject = app.world_mut().spawn(Name::new("Subject")).id();
        press(&mut app);
        let world = app.world_mut();
        let pause = world
            .query::<(Entity, &TimeControl)>()
            .iter(world)
            .find(|(_, control)| **control == TimeControl::Pause)
            .unwrap()
            .0;
        click(&mut app, pause);
        assert!(app.world().resource::<Time<Virtual>>().is_paused());
        app.world_mut().resource_mut::<InspectorSelection>().0 =
            Some(InspectableEntity::new(subject, InspectorSource::Local));
        app.update();
        let sections = detail_sections(&mut app);

        let late = app.world_mut().spawn(Name::new("Late")).id();
        app.world_mut().entity_mut(subject).insert(Extra);
        for _ in 0..3 {
            app.update();
        }
        assert_eq!(row_count(&mut app, late), 1);
        assert_eq!(detail_sections(&mut app), sections + 1);
    }

    #[test]
    fn picking_from_the_resources_tab_selects_and_shows_the_entity_tree() {
        use bevy_picking::{
            backend::{HitData, PointerHits},
            pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
        };

        let mut app = test_app();
        press(&mut app);
        activate(&mut app, RESOURCES);
        assert!(!shows(&mut app, ENTITIES));
        let root = app.world_mut().spawn(Name::new("Root")).id();
        let subject = app
            .world_mut()
            .spawn((Name::new("Subject"), ChildOf(root)))
            .id();
        let camera = app.world_mut().spawn_empty().id();
        for action in [
            PointerAction::Press(PointerButton::Primary),
            PointerAction::Release(PointerButton::Primary),
        ] {
            app.world_mut().write_message(PointerHits::new(
                PointerId::Mouse,
                alloc::vec![(subject, HitData::new(camera, 1.0, None, None))],
                0.0,
            ));
            app.world_mut().write_message(PointerInput::new(
                PointerId::Mouse,
                Location {
                    target: bevy_camera::NormalizedRenderTarget::None {
                        width: 1,
                        height: 1,
                    },
                    position: bevy_math::Vec2::ZERO,
                },
                action,
            ));
            app.update();
        }
        assert_eq!(
            app.world().resource::<InspectorSelection>().0,
            Some(InspectableEntity::new(subject, InspectorSource::Local))
        );
        assert!(shows(&mut app, ENTITIES));
        assert!(!shows(&mut app, RESOURCES));
        app.update();
        let tree = single::<With<InspectorTreeView>>(&mut app);
        let row = app
            .world()
            .resource::<crate::entity_tree::TreeRowIndex>()
            .row(subject, InspectorSource::Local);
        assert!(row.is_some());
        assert_eq!(app.world().get::<SelectedTreeItem>(tree).unwrap().0, row);
    }

    #[derive(Component, Default, Clone)]
    struct AppPanel;

    fn app_panel() -> impl Scene {
        bsn! { AppPanel }
    }

    #[derive(Component, Default, Clone)]
    struct OtherPanel;

    fn register(app: &mut App, key: &str, title: &str, placement: InspectorPanelPlacement) {
        app.register_inspector_panel(key, InspectorPanel::new(title, placement, app_panel));
    }

    fn group_tabs(app: &mut App, panel: &str) -> (Vec<String>, Option<String>) {
        let tree = dock_tree(app);
        let (leaf, _) = tree.find_panel(panel).unwrap();
        let leaf = tree.leaf(leaf).unwrap();
        (
            leaf.tabs()
                .iter()
                .map(|tab| tab.panel.as_str().into())
                .collect(),
            leaf.active_tab().map(|tab| tab.panel.as_str().into()),
        )
    }

    fn panel_content(app: &mut App, panel: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &DockPanelContent)>()
            .iter(world)
            .find(|(_, content)| content.panel.as_str() == panel)
            .unwrap()
            .0
    }

    fn title(app: &mut App, panel: &str) -> String {
        let content = panel_content(app, panel);
        app.world()
            .get::<DockPanelTitle>(content)
            .unwrap()
            .0
            .clone()
    }

    fn center(tree: &DockTree) -> DockNodeId {
        tree.leaves()
            .find(|(_, leaf)| leaf.is_persistent())
            .unwrap()
            .0
    }

    #[test]
    fn a_registered_panel_is_a_tab_in_its_group_with_its_title_and_content() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Right,
        );
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        assert_eq!(active.as_deref(), Some(DETAILS));
        assert_eq!(title(&mut app, "app.stats"), "Stats");

        let content = panel_content(&mut app, "app.stats");
        let body = single::<With<AppPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        assert_eq!(app.world().get::<Node>(body).unwrap().flex_grow, 1.0);
        let overlay = overlays(&mut app)[0];
        let under_overlay = app
            .world_mut()
            .run_system_once(move |parents: Query<&ChildOf>| {
                parents.iter_ancestors(body).any(|entity| entity == overlay)
            })
            .unwrap();
        assert!(under_overlay);
    }

    #[test]
    fn a_bottom_group_is_created_below_the_app_only_when_a_panel_asks_for_it() {
        let mut app = test_app();
        for (key, title) in [("app.log", "Log"), ("app.console", "Console")] {
            register(&mut app, key, title, InspectorPanelPlacement::Bottom);
        }
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, "app.log");
        assert_eq!(tabs, ["app.log", "app.console"]);
        assert_eq!(active.as_deref(), Some("app.log"));

        let tree = dock_tree(&mut app);
        let center = center(&tree);
        let (bottom, _) = tree.find_panel("app.log").unwrap();
        let column = tree.parent_of(center).unwrap();
        assert_eq!(tree.parent_of(bottom), Some(column));
        assert_eq!(tree.parent_of(column), Some(tree.root()));
        let column = tree.node(column).unwrap().as_split().unwrap();
        assert_eq!(column.orientation(), DockEdge::Bottom.orientation());
        let nodes: Vec<DockNodeId> = column.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [center, bottom]);
        assert!(column.children()[0].size > column.children()[1].size);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        assert_eq!(root.children().len(), 3);
        assert_eq!(title(&mut app, "app.console"), "Console");
    }

    #[test]
    fn a_key_with_no_registration_gets_an_empty_panel_titled_with_the_key() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "other.build.panel").unwrap();
        app.update();
        assert_eq!(title(&mut app, "other.build.panel"), "other.build.panel");
        let content = panel_content(&mut app, "other.build.panel");
        assert!(app.world().get::<Children>(content).is_none());
    }

    #[test]
    fn panels_registered_before_and_after_the_plugin_follow_the_inspectors_own() {
        let mut app = test_app_with(|app| {
            register(app, "app.early", "Early", InspectorPanelPlacement::Left);
        });
        register(&mut app, "app.late", "Late", InspectorPanelPlacement::Left);
        press(&mut app);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES, "app.early", "app.late"]);
        assert_eq!(active.as_deref(), Some(ENTITIES));
        assert_eq!(title(&mut app, "app.early"), "Early");
        assert_eq!(title(&mut app, "app.late"), "Late");
    }

    #[test]
    fn a_panel_registered_while_the_overlay_is_open_joins_its_group() {
        let mut app = test_app();
        press(&mut app);
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Right,
        );
        register(&mut app, "app.log", "Log", InspectorPanelPlacement::Bottom);
        app.update();
        let (tabs, active) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
        assert_eq!(active.as_deref(), Some(DETAILS));
        assert!(shows(&mut app, DETAILS));
        assert_eq!(title(&mut app, "app.stats"), "Stats");

        let tree = dock_tree(&mut app);
        let (bottom, _) = tree.find_panel("app.log").unwrap();
        assert_eq!(tree.parent_of(bottom), tree.parent_of(center(&tree)));
        assert_eq!(title(&mut app, "app.log"), "Log");
    }

    #[test]
    fn a_key_registered_after_its_tab_was_built_gets_its_title_and_content() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "app.stats").unwrap();
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "app.stats");

        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Right,
        );
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "Stats");
        let content = panel_content(&mut app, "app.stats");
        let body = single::<With<AppPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        let (tabs, _) = group_tabs(&mut app, "app.stats");
        assert_eq!(tabs, ["app.stats"]);
    }

    #[test]
    fn registering_a_key_again_rebuilds_only_its_open_tab() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Right,
        );
        press(&mut app);
        let tree_view = single::<With<InspectorTreeView>>(&mut app);
        let content = panel_content(&mut app, "app.stats");

        app.register_inspector_panel(
            "app.stats",
            InspectorPanel::new("Totals", InspectorPanelPlacement::Left, || {
                bsn! { OtherPanel }
            }),
        );
        app.update();
        assert_eq!(title(&mut app, "app.stats"), "Totals");
        let world = app.world_mut();
        assert_eq!(world.query::<&AppPanel>().iter(world).count(), 0);
        let body = single::<With<OtherPanel>>(&mut app);
        assert_eq!(
            app.world().get::<ChildOf>(body).map(ChildOf::parent),
            Some(content)
        );
        assert_eq!(single::<With<InspectorTreeView>>(&mut app), tree_view);
        let (tabs, _) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS, "app.stats"]);
    }

    fn open_panel(app: &mut App, key: &str) {
        app.world_mut().trigger(OpenInspectorPanel::new(key));
        app.update();
    }

    fn close_panel(app: &mut App, key: &str) {
        app.world_mut().trigger(CloseInspectorPanel::new(key));
        app.update();
    }

    fn is_open(app: &mut App, key: &str) -> bool {
        app.world().resource::<InspectorPanels>().is_open(key)
    }

    #[derive(Debug, PartialEq)]
    struct MenuEntry {
        key: String,
        title: String,
        checked: bool,
    }

    fn menu_entries(app: &mut App) -> Vec<MenuEntry> {
        let menu = single::<With<PanelMenu>>(app);
        app.world_mut()
            .run_system_once(
                move |children: Query<&Children>,
                      items: Query<(
                    &PanelMenuItem,
                    Has<Checked>,
                    Has<Checkable>,
                    &AccessibilityNode,
                )>,
                      checks: Query<(&PanelMenuCheck, &Visibility)>,
                      texts: Query<&bevy_ui::widget::Text>| {
                    children
                        .get(menu)
                        .unwrap()
                        .iter()
                        .map(|item| {
                            let (PanelMenuItem(key), checked, checkable, node) =
                                items.get(item).unwrap();
                            assert!(checkable);
                            assert_eq!(node.role(), Role::MenuItemCheckBox);
                            let mut title = None;
                            for entity in children.iter_descendants(item) {
                                if let Ok((check, visibility)) = checks.get(entity) {
                                    assert_eq!(&check.0, key);
                                    assert_eq!(*visibility == Visibility::Inherited, checked);
                                }
                                if let Ok(text) = texts.get(entity) {
                                    title = Some(text.0.clone());
                                }
                            }
                            MenuEntry {
                                key: key.clone(),
                                title: title.unwrap(),
                                checked,
                            }
                        })
                        .collect::<Vec<_>>()
                },
            )
            .unwrap()
    }

    fn entry(key: &str, title: &str, checked: bool) -> MenuEntry {
        MenuEntry {
            key: key.into(),
            title: title.into(),
            checked,
        }
    }

    fn menu_item(app: &mut App, key: &str) -> Entity {
        let world = app.world_mut();
        world
            .query::<(Entity, &PanelMenuItem)>()
            .iter(world)
            .find(|(_, item)| item.0 == key)
            .unwrap()
            .0
    }

    fn menu_items(app: &mut App) -> Vec<Entity> {
        let menu = single::<With<PanelMenu>>(app);
        app.world().get::<Children>(menu).unwrap().to_vec()
    }

    fn menu_is_open(app: &mut App) -> bool {
        let menu = single::<With<PanelMenu>>(app);
        app.world().get::<Visibility>(menu) == Some(&Visibility::Visible)
            && app.world().get::<MenuFocusState>(menu) == Some(&MenuFocusState::Open)
    }

    fn open_menu(app: &mut App) {
        let button = single::<With<FeathersMenuButton>>(app);
        app.world_mut().trigger(MenuEvent {
            source: button,
            action: MenuAction::Open(NavAction::First),
        });
        app.update();
        assert!(menu_is_open(app));
    }

    fn choose(app: &mut App, key: &str) {
        let item = menu_item(app, key);
        let input = KeyboardInput {
            key_code: KeyCode::Enter,
            logical_key: Key::Enter,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: item,
        };
        app.world_mut()
            .trigger(FocusedInput::new(item, input, item));
        app.update();
    }

    #[test]
    fn a_closed_panel_loses_its_tab_and_stays_closed_when_another_panel_is_registered() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());
        assert!(!is_open(&mut app, RESOURCES));
        let world = app.world_mut();
        assert_eq!(
            world.query::<&InspectorResourceList>().iter(world).count(),
            0
        );

        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Left,
        );
        app.update();
        let (tabs, _) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, "app.stats"]);
        assert!(!is_open(&mut app, RESOURCES));

        app.register_inspector_panel(
            RESOURCES,
            InspectorPanel::new("Resources", InspectorPanelPlacement::Left, app_panel),
        );
        app.update();
        assert!(!is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());
    }

    #[test]
    fn panels_closed_or_opened_before_the_overlay_is_first_shown_shape_its_dock() {
        let mut app = test_app();
        app.update();
        app.world_mut().trigger(CloseInspectorPanel::new(RESOURCES));
        app.world_mut().trigger(CloseInspectorPanel::new(DETAILS));
        app.world_mut().trigger(OpenInspectorPanel::new(DETAILS));
        assert!(!is_open(&mut app, RESOURCES));
        assert!(is_open(&mut app, DETAILS));
        assert!(is_open(&mut app, ENTITIES));
        assert!(!is_open(&mut app, "app.unknown"));

        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.find_panel(RESOURCES).is_none());
        let (tabs, _) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES]);
        let (tabs, _) = group_tabs(&mut app, DETAILS);
        assert_eq!(tabs, [DETAILS]);
        assert_eq!(tree.leaves().count(), 3);

        press(&mut app);
        open_panel(&mut app, RESOURCES);
        assert!(is_open(&mut app, RESOURCES));
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
    }

    #[test]
    fn opening_a_closed_panel_puts_it_back_in_its_placement_group() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        open_panel(&mut app, RESOURCES);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
        assert!(shows(&mut app, RESOURCES));

        close_panel(&mut app, DETAILS);
        open_panel(&mut app, DETAILS);
        let tree = dock_tree(&mut app);
        let (right, _) = tree.find_panel(DETAILS).unwrap();
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        let (left, _) = tree.find_panel(ENTITIES).unwrap();
        assert_eq!(nodes, [left, center(&tree), right]);
        assert!(shows(&mut app, DETAILS));
    }

    #[test]
    fn opening_an_open_panel_makes_it_the_active_tab() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        open_panel(&mut app, RESOURCES);
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(RESOURCES));
        assert_eq!(dock_tree(&mut app).leaves().count(), tree.leaves().count());
        assert!(shows(&mut app, RESOURCES));
        assert!(!shows(&mut app, ENTITIES));
    }

    #[test]
    fn closing_the_last_panel_of_a_side_group_keeps_the_center_and_the_other_side() {
        let mut app = test_app();
        press(&mut app);
        let tree = dock_tree(&mut app);
        let center = center(&tree);
        let center_group = group(&mut app, center);
        let (left, _) = tree.find_panel(ENTITIES).unwrap();

        close_panel(&mut app, DETAILS);
        let tree = dock_tree(&mut app);
        let root = tree.node(tree.root()).unwrap().as_split().unwrap();
        let nodes: Vec<DockNodeId> = root.children().iter().map(|child| child.node).collect();
        assert_eq!(nodes, [left, center]);
        assert!(tree.leaf(center).unwrap().is_persistent());
        assert_eq!(group(&mut app, center), center_group);
        assert!(see_through(&mut app, center_group));
        let (tabs, active) = group_tabs(&mut app, ENTITIES);
        assert_eq!(tabs, [ENTITIES, RESOURCES]);
        assert_eq!(active.as_deref(), Some(ENTITIES));
        assert!(!shows(&mut app, DETAILS));
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn the_panel_menu_lists_panels_in_order_checks_open_ones_and_toggles_them() {
        let mut app = test_app();
        press(&mut app);
        close_panel(&mut app, RESOURCES);
        assert_eq!(
            menu_entries(&mut app),
            [
                entry(ENTITIES, "Entities", true),
                entry(RESOURCES, "Resources", false),
                entry(DETAILS, "Details", true),
            ]
        );

        open_menu(&mut app);
        choose(&mut app, RESOURCES);
        assert!(!menu_is_open(&mut app));
        assert!(is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_some());

        open_menu(&mut app);
        choose(&mut app, DETAILS);
        assert!(!is_open(&mut app, DETAILS));
        assert!(dock_tree(&mut app).find_panel(DETAILS).is_none());
        assert_eq!(
            menu_entries(&mut app),
            [
                entry(ENTITIES, "Entities", true),
                entry(RESOURCES, "Resources", true),
                entry(DETAILS, "Details", false),
            ]
        );
    }

    #[test]
    fn hiding_the_overlay_closes_the_panel_menu() {
        let mut app = test_app();
        press(&mut app);
        open_menu(&mut app);
        assert!(app.world().resource::<InputFocus>().get().is_some());

        press(&mut app);
        let menu = single::<With<PanelMenu>>(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(menu),
            Some(&Visibility::Hidden)
        );
        assert_eq!(app.world().resource::<InputFocus>().get(), None);

        press(&mut app);
        assert_eq!(
            app.world().get::<Visibility>(menu),
            Some(&Visibility::Hidden)
        );
    }

    #[test]
    fn a_panel_registered_after_the_menu_was_built_appears_in_it() {
        let mut app = test_app();
        press(&mut app);
        assert_eq!(menu_entries(&mut app).len(), 3);
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Right,
        );
        app.update();
        let entries = menu_entries(&mut app);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[3], entry("app.stats", "Stats", true));

        close_panel(&mut app, "app.stats");
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("app.stats", "Stats", false)
        );
    }

    #[test]
    fn an_open_menu_keeps_its_entries_until_a_title_or_key_changes() {
        let mut app = test_app();
        press(&mut app);
        let items = menu_items(&mut app);
        open_menu(&mut app);

        close_panel(&mut app, RESOURCES);
        app.register_inspector_panel(
            DETAILS,
            InspectorPanel::new("Details", InspectorPanelPlacement::Right, app_panel),
        );
        app.update();
        assert_eq!(menu_items(&mut app), items);
        assert!(menu_is_open(&mut app));
        assert_eq!(
            menu_entries(&mut app)[1],
            entry(RESOURCES, "Resources", false)
        );

        app.register_inspector_panel(
            DETAILS,
            InspectorPanel::new("Properties", InspectorPanelPlacement::Right, app_panel),
        );
        app.update();
        assert_ne!(menu_items(&mut app), items);
        assert_eq!(
            menu_entries(&mut app)[2],
            entry(DETAILS, "Properties", true)
        );
    }

    #[test]
    fn a_closed_key_with_no_registration_stays_in_the_menu_and_reopens() {
        let mut app = test_app();
        press(&mut app);
        let dock = single::<With<OverlayDock>>(&mut app);
        let mut tree = app.world_mut().get_mut::<DockTree>(dock).unwrap();
        let center = center(&tree);
        tree.add_tab(center, "other.build.panel").unwrap();
        app.update();
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", true)
        );

        close_panel(&mut app, "other.build.panel");
        assert!(dock_tree(&mut app)
            .find_panel("other.build.panel")
            .is_none());
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", false)
        );

        open_menu(&mut app);
        choose(&mut app, "other.build.panel");
        let tree = dock_tree(&mut app);
        let (bottom, _) = tree.find_panel("other.build.panel").unwrap();
        assert_eq!(tree.parent_of(bottom), tree.parent_of(center));
        assert_eq!(title(&mut app, "other.build.panel"), "other.build.panel");
        assert_eq!(
            menu_entries(&mut app)[3],
            entry("other.build.panel", "other.build.panel", true)
        );
    }

    #[test]
    fn the_overlay_registers_the_panel_and_overlay_actions() {
        let app = test_app();
        let actions = app.world().resource::<EditorActions>();
        for id in [
            ToggleInspectorOverlay::ID,
            OpenPanel::ID,
            ClosePanel::ID,
            TogglePanel::ID,
        ] {
            assert!(actions.contains(id), "{id} is not registered");
        }
    }

    #[test]
    fn running_the_toggle_overlay_action_shows_and_hides_the_overlay() {
        let mut app = test_app();
        app.update();
        assert!(overlays(&mut app).is_empty());

        let result = app
            .world_mut()
            .run_editor_action_by_id(ToggleInspectorOverlay::ID);
        assert_eq!(result.unwrap(), ActionResult::Finished);
        app.update();
        let overlay = overlays(&mut app)[0];
        assert!(shows(&mut app, ENTITIES));

        app.world_mut()
            .run_editor_action::<ToggleInspectorOverlay>()
            .unwrap();
        app.update();
        assert_eq!(
            app.world().get::<Visibility>(overlay),
            Some(&Visibility::Hidden)
        );
        assert!(!shows(&mut app, ENTITIES));

        app.world_mut()
            .run_editor_action::<ToggleInspectorOverlay>()
            .unwrap();
        app.update();
        assert_eq!(overlays(&mut app), [overlay]);
        assert!(shows(&mut app, ENTITIES));
    }

    #[test]
    fn a_panel_menu_entry_runs_toggle_panel_with_its_key() {
        let mut app = test_app();
        press(&mut app);
        let item = menu_item(&mut app, RESOURCES);
        assert_eq!(
            app.world().get::<RunAction>(item),
            Some(&RunAction::new::<TogglePanel>().with_args(TogglePanel::args(RESOURCES)))
        );

        click(&mut app, item);
        assert!(!is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_none());

        let item = menu_item(&mut app, RESOURCES);
        click(&mut app, item);
        assert!(is_open(&mut app, RESOURCES));
        assert!(dock_tree(&mut app).find_panel(RESOURCES).is_some());
    }

    #[test]
    fn panels_opened_and_closed_by_id_before_the_overlay_is_first_shown_shape_its_dock() {
        let mut app = test_app();
        register(
            &mut app,
            "app.stats",
            "Stats",
            InspectorPanelPlacement::Bottom,
        );
        app.update();
        let world = app.world_mut();
        world
            .run_editor_action_by_id_with(ClosePanel::ID, ClosePanel::args("app.stats"))
            .unwrap();
        world
            .run_editor_action_by_id_with(ClosePanel::ID, ClosePanel::args(RESOURCES))
            .unwrap();
        assert!(!is_open(&mut app, "app.stats"));

        app.world_mut()
            .run_editor_action_by_id_with(OpenPanel::ID, OpenPanel::args("app.stats"))
            .unwrap();
        assert!(is_open(&mut app, "app.stats"));
        assert!(overlays(&mut app).is_empty());

        press(&mut app);
        let tree = dock_tree(&mut app);
        assert!(tree.find_panel("app.stats").is_some());
        assert!(tree.find_panel(RESOURCES).is_none());
        assert_eq!(title(&mut app, "app.stats"), "Stats");
    }

    #[test]
    fn the_panel_actions_require_a_key() {
        let mut app = test_app();
        let result = app.world_mut().run_editor_action::<OpenPanel>();
        assert!(matches!(result, Err(ActionError::Argument { .. })));
    }
}
