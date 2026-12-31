use alloc::{boxed::Box, string::String, vec::Vec};

use bevy_app::App;
use bevy_ecs::{
    change_detection::{DetectChanges, Ref},
    component::Component,
    entity::Entity,
    hierarchy::ChildOf,
    query::With,
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
};
use bevy_feathers::controls::FeathersButtonGroup;
use bevy_input_focus::InputFocus;
use bevy_scene::prelude::*;
use bevy_ui::{ComputedNode, Display, Node};

type SceneFn = Box<dyn Fn() -> Box<dyn Scene> + Send + Sync>;

fn boxed_scene<S: Scene>(scene: impl Fn() -> S + Send + Sync + 'static) -> SceneFn {
    Box::new(move || -> Box<dyn Scene> { Box::new(scene()) })
}

struct Slot<P> {
    key: String,
    place: P,
    order: i32,
    scene: SceneFn,
    /// The slots next to each other with the same group are joined.
    group: Option<String>,
    revision: u64,
}

/// Keyed scenes placed in one of a few places and sorted by order within each.
pub(crate) struct Slots<P> {
    slots: Vec<Slot<P>>,
    next_revision: u64,
}

impl<P> Default for Slots<P> {
    fn default() -> Self {
        Self {
            slots: Vec::new(),
            next_revision: 0,
        }
    }
}

impl<P: Copy + PartialEq> Slots<P> {
    fn insert(&mut self, key: String, place: P, order: i32, scene: SceneFn) {
        self.insert_in_group(key, place, order, scene, None);
    }

    fn insert_in_group(
        &mut self,
        key: String,
        place: P,
        order: i32,
        scene: SceneFn,
        group: Option<String>,
    ) {
        let revision = self.next_revision;
        self.next_revision += 1;
        let slot = Slot {
            key,
            place,
            order,
            scene,
            group,
            revision,
        };
        match self.slots.iter_mut().find(|old| old.key == slot.key) {
            Some(old) => *old = slot,
            None => self.slots.push(slot),
        }
    }

    fn remove(&mut self, key: &str) -> bool {
        let before = self.slots.len();
        self.slots.retain(|slot| slot.key != key);
        self.slots.len() != before
    }

    fn place(&mut self, key: &str, place: P, order: i32) -> bool {
        let Some(slot) = self.slots.iter_mut().find(|slot| slot.key == key) else {
            return false;
        };
        slot.place = place;
        slot.order = order;
        true
    }

    fn get(&self, key: &str) -> Option<(P, i32)> {
        self.slots
            .iter()
            .find(|slot| slot.key == key)
            .map(|slot| (slot.place, slot.order))
    }

    fn keys(&self, place: P) -> Vec<&str> {
        self.sorted(place).map(|slot| slot.key.as_str()).collect()
    }

    fn sorted(&self, place: P) -> impl Iterator<Item = &Slot<P>> {
        let mut slots: Vec<&Slot<P>> = self.slots.iter().filter(|s| s.place == place).collect();
        slots.sort_by_key(|slot| slot.order);
        slots.into_iter()
    }
}

/// The scenes a slot container has spawned, by key and revision, in display order.
#[derive(Component, Clone, Debug, Default)]
pub(crate) struct BuiltSlots {
    slots: Vec<(String, u64, Entity)>,
    /// The groups that hold those that are joined.
    groups: Vec<Entity>,
}

/// Spawns the scenes of `slots` in `place` as the children of `container` or of groups in it, keeping the entities
/// whose key and revision did not change, and clears the input focus held under a despawned one.
fn rebuild<P: Copy + PartialEq>(
    slots: &Slots<P>,
    place: P,
    container: Entity,
    built: &mut BuiltSlots,
    focus: &mut Option<ResMut<InputFocus>>,
    parents: &Query<&ChildOf>,
    commands: &mut Commands,
) {
    let wanted: Vec<&Slot<P>> = slots.sorted(place).collect();
    if built
        .slots
        .iter()
        .map(|(key, revision, _)| (key.as_str(), *revision))
        .eq(wanted.iter().map(|slot| (slot.key.as_str(), slot.revision)))
    {
        return;
    }
    let mut stale = core::mem::take(&mut built.slots);
    for slot in wanted {
        let kept = stale
            .iter()
            .position(|(key, revision, _)| *key == slot.key && *revision == slot.revision);
        let entity = match kept {
            Some(index) => stale.remove(index).2,
            None => commands.spawn_scene((slot.scene)()).id(),
        };
        built.slots.push((slot.key.clone(), slot.revision, entity));
    }
    for (.., entity) in stale {
        if let Some(focus) = focus.as_mut()
            && focus.get().is_some_and(|focused| {
                focused == entity || parents.iter_ancestors(focused).any(|e| e == entity)
            })
        {
            focus.clear();
        }
        commands.entity(entity).despawn();
    }
    let old_groups = core::mem::take(&mut built.groups);
    let entities = built.slots.iter().map(|(.., entity)| *entity);
    let slots = slots.sorted(place).zip(entities).collect::<Vec<_>>();
    let mut order = Vec::new();
    for joined in slots.chunk_by(|(a, _), (b, _)| a.group.is_some() && a.group == b.group) {
        let entities = joined.iter().map(|(_, entity)| *entity).collect::<Vec<_>>();
        if joined[0].0.group.is_none() {
            order.extend(entities);
            continue;
        }
        let group = commands.spawn_scene(bsn! { @FeathersButtonGroup }).id();
        commands.entity(group).replace_children(&entities);
        built.groups.push(group);
        order.push(group);
    }
    commands.entity(container).replace_children(&order);
    for group in old_groups {
        commands.entity(group).despawn();
    }
}

/// Where an [`EditorRow`] sits in the editor presentation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditorRowPosition {
    /// Above the dock.
    #[default]
    Above,
    /// Below the dock.
    Below,
}

/// A row of the editor presentation, such as the menu bar, built by a scene function.
pub struct EditorRow {
    position: EditorRowPosition,
    order: i32,
    scene: SceneFn,
}

impl EditorRow {
    /// A row at `position`, placed by `order` among the rows there, lowest first.
    pub fn new<S: Scene>(
        position: EditorRowPosition,
        order: i32,
        scene: impl Fn() -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            position,
            order,
            scene: boxed_scene(scene),
        }
    }

    /// A row above the dock.
    pub fn above<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::new(EditorRowPosition::Above, order, scene)
    }

    /// A row below the dock.
    pub fn below<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::new(EditorRowPosition::Below, order, scene)
    }
}

/// The rows of the editor presentation by key, above and below its dock.
///
/// The rows at each position are shown top to bottom by ascending order, and rows of equal order
/// in registration order. [`EditorPlugin`](crate::EditorPlugin) registers the menu bar under
/// [`MENU_BAR`](Self::MENU_BAR) above the dock and the status bar under
/// [`STATUS_BAR`](Self::STATUS_BAR) below it, both with order 0. A row whose registration did not
/// change keeps its entities when this changes.
#[derive(Resource, Default)]
pub struct EditorRows {
    slots: Slots<EditorRowPosition>,
}

impl EditorRows {
    /// The key of the menu bar.
    pub const MENU_BAR: &'static str = "editor.menu_bar";
    /// The key of the status bar.
    pub const STATUS_BAR: &'static str = "editor.status_bar";

    /// Registers `row` under `key`, replacing the row registered there.
    pub fn insert(&mut self, key: impl Into<String>, row: EditorRow) -> &mut Self {
        self.slots
            .insert(key.into(), row.position, row.order, row.scene);
        self
    }

    /// Removes the row under `key`. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        self.slots.remove(key)
    }

    /// Moves the row under `key` to `position` with `order`. A row that stays at its position keeps
    /// its entities, and one moved to the other position is spawned again there. Returns whether
    /// there was one.
    pub fn move_row(&mut self, key: &str, position: EditorRowPosition, order: i32) -> bool {
        self.slots.place(key, position, order)
    }

    /// The position and order of the row under `key`.
    pub fn get(&self, key: &str) -> Option<(EditorRowPosition, i32)> {
        self.slots.get(key)
    }

    /// The keys of the rows at `position`, top to bottom.
    pub fn keys(&self, position: EditorRowPosition) -> Vec<&str> {
        self.slots.keys(position)
    }
}

/// The part of the status bar an [`EditorStatusItem`] sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditorStatusSide {
    /// The left end.
    #[default]
    Left,
    /// The middle.
    Middle,
    /// The right end.
    Right,
}

/// An item of the editor's status bar, built by a scene function.
pub struct EditorStatusItem {
    side: EditorStatusSide,
    order: i32,
    scene: SceneFn,
}

impl EditorStatusItem {
    /// An item on `side`, placed by `order` among the items there, lowest first from the left.
    pub fn new<S: Scene>(
        side: EditorStatusSide,
        order: i32,
        scene: impl Fn() -> S + Send + Sync + 'static,
    ) -> Self {
        Self {
            side,
            order,
            scene: boxed_scene(scene),
        }
    }

    /// An item on the left side.
    pub fn left<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::new(EditorStatusSide::Left, order, scene)
    }

    /// An item in the middle.
    pub fn middle<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::new(EditorStatusSide::Middle, order, scene)
    }

    /// An item on the right side.
    pub fn right<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self::new(EditorStatusSide::Right, order, scene)
    }
}

/// The items of the editor's status bar by key.
///
/// The items on each side are shown left to right by ascending order, and items of equal order in
/// registration order. [`EditorPlugin`](crate::EditorPlugin) registers the inspector mode under
/// [`MODE`](Self::MODE) with order 0 and the frame rate under [`FRAME_TIME`](Self::FRAME_TIME)
/// with order 10, both on the left. An item whose registration did not change keeps its entities
/// when this changes.
#[derive(Resource, Default)]
pub struct EditorStatusItems {
    slots: Slots<EditorStatusSide>,
}

impl EditorStatusItems {
    /// The key of the item showing the inspector mode.
    pub const MODE: &'static str = "editor.status.mode";
    /// The key of the item showing the frame rate and frame time.
    pub const FRAME_TIME: &'static str = "editor.status.frame_time";

    /// Registers `item` under `key`, replacing the item registered there.
    pub fn insert(&mut self, key: impl Into<String>, item: EditorStatusItem) -> &mut Self {
        self.slots
            .insert(key.into(), item.side, item.order, item.scene);
        self
    }

    /// Removes the item under `key`. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        self.slots.remove(key)
    }

    /// Moves the item under `key` to `side` with `order`. An item that stays on its side keeps its
    /// entities, and one moved to the other side is spawned again there. Returns whether there
    /// was one.
    pub fn move_item(&mut self, key: &str, side: EditorStatusSide, order: i32) -> bool {
        self.slots.place(key, side, order)
    }

    /// The side and order of the item under `key`.
    pub fn get(&self, key: &str) -> Option<(EditorStatusSide, i32)> {
        self.slots.get(key)
    }

    /// The keys of the items on `side`, left to right.
    pub fn keys(&self, side: EditorStatusSide) -> Vec<&str> {
        self.slots.keys(side)
    }
}

/// The part of the scene pane header a [`ScenePaneTool`] sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScenePaneToolSide {
    /// After the menus, for what changes the scene.
    #[default]
    Middle,
    /// The right end, for what the view shows.
    Right,
}

/// A tool in the scene pane header, such as a button that chooses what a drag in the viewport does,
/// built by a scene function.
pub struct ScenePaneTool {
    side: ScenePaneToolSide,
    order: i32,
    scene: SceneFn,
    group: Option<String>,
}

impl ScenePaneTool {
    /// A tool after the menus, placed by `order` among the others there, lowest first from the left.
    pub fn new<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self {
            side: ScenePaneToolSide::Middle,
            order,
            scene: boxed_scene(scene),
            group: None,
        }
    }

    /// A tool at the right end, placed by `order` among the others there, lowest first from the left.
    pub fn right<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self {
            side: ScenePaneToolSide::Right,
            ..Self::new(order, scene)
        }
    }

    /// Joins the tool with those next to it that have the same `group`. A joined tool is a button, or a
    /// menu with a button.
    pub fn in_group(mut self, group: impl Into<String>) -> Self {
        self.group = Some(group.into());
        self
    }
}

/// The tools in the scene pane header by key.
///
/// Those on each side are shown left to right by ascending order, and tools of equal order in
/// registration order. [`EditorViewportPlugin`](crate::EditorViewportPlugin) registers those with a
/// key below, in the order of the keys and with the orders 0, 10, 20 and so on. A tool whose
/// registration did not change keeps its entities when this changes.
#[derive(Resource, Default)]
pub struct ScenePaneTools {
    slots: Slots<ScenePaneToolSide>,
}

impl ScenePaneTools {
    /// The key of the button that hides the handles.
    pub const SELECT: &'static str = "editor.tool.select";
    /// The key of the button that shows the handles for moving.
    pub const MOVE: &'static str = "editor.tool.move";
    /// The key of the button that shows the handles for rotating.
    pub const ROTATE: &'static str = "editor.tool.rotate";
    /// The key of the button that shows the handles for scaling.
    pub const SCALE: &'static str = "editor.tool.scale";
    /// The group of the buttons above.
    pub const TOOLS: &'static str = "editor.tool";
    /// The key of the menu with the axes and the pivot of the handles.
    pub const SPACE: &'static str = "editor.tool.space";
    /// The key of the button that turns snapping on and off.
    pub const SNAPPING: &'static str = "editor.snapping";
    /// The key of the menu with the steps of the snapping, which is also the group of both.
    pub const STEPS: &'static str = "editor.snapping.steps";
    /// The key of the button that shows and hides the grid.
    pub const GRID: &'static str = "editor.viewport.grid";
    /// The key of the menu with the look of the grid, which is also the group of both.
    pub const GRID_MENU: &'static str = "editor.viewport.grid.menu";
    /// The key of the button that shows and hides the overlays.
    pub const OVERLAYS: &'static str = "editor.viewport.overlays";
    /// The key of the menu with the overlays, which is also the group of both.
    pub const OVERLAY_MENU: &'static str = "editor.viewport.overlays.menu";

    /// Registers `tool` under `key`, replacing the tool registered there.
    pub fn insert(&mut self, key: impl Into<String>, tool: ScenePaneTool) -> &mut Self {
        let ScenePaneTool {
            side,
            order,
            scene,
            group,
        } = tool;
        self.slots
            .insert_in_group(key.into(), side, order, scene, group);
        self
    }

    /// Removes the tool under `key`. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        self.slots.remove(key)
    }

    /// The keys of the tools on `side`, left to right.
    pub fn keys(&self, side: ScenePaneToolSide) -> Vec<&str> {
        self.slots.keys(side)
    }
}

/// An item at the right of the title bar, such as a button, built by a scene function.
pub struct EditorTitleItem {
    order: i32,
    scene: SceneFn,
}

impl EditorTitleItem {
    /// An item placed by `order` among the others, lowest first from the left.
    pub fn new<S: Scene>(order: i32, scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self {
            order,
            scene: boxed_scene(scene),
        }
    }
}

/// The items at the right of the title bar by key.
///
/// They are shown left to right by ascending order, and items of equal order in registration
/// order. [`EditorPlugin`](crate::EditorPlugin) registers the Edit and Preview toggle under
/// [`MODE`](Self::MODE), the dropdown with the presentation under
/// [`PRESENTATION`](Self::PRESENTATION) and the time controls under
/// [`TIME_CONTROLS`](Self::TIME_CONTROLS) with the orders 0, 10 and 20. An item whose registration did
/// not change keeps its entities when this changes. The dropdown is hidden in a title bar that is not
/// [`WIDE`](Self::WIDE).
#[derive(Resource, Default)]
pub struct EditorTitleItems {
    slots: Slots<()>,
}

impl EditorTitleItems {
    /// The width of the title bar from which on there is room for everything. In a narrower one,
    /// items use a [`HeaderBreakpoint`] to leave the space to the tabs of the documents.
    pub const WIDE: f32 = 1200.0;
    /// The width of the title bar below which the menus scroll and the name of the engine is hidden.
    pub const NARROW: f32 = 800.0;
    /// The height of the controls in the title bar.
    pub const CONTROL_HEIGHT: f32 = 22.0;
    /// The key of the Edit and Preview toggle.
    pub const MODE: &'static str = "editor.title.mode";
    /// The key of the dropdown with the presentation.
    pub const PRESENTATION: &'static str = "editor.title.presentation";
    /// The key of the controls for the time of the app the editor runs in.
    pub const TIME_CONTROLS: &'static str = "editor.title.time_controls";

    /// Registers `item` under `key`, replacing the item registered there.
    pub fn insert(&mut self, key: impl Into<String>, item: EditorTitleItem) -> &mut Self {
        self.slots.insert(key.into(), (), item.order, item.scene);
        self
    }

    /// Removes the item under `key`. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        self.slots.remove(key)
    }

    /// The keys of the items, left to right.
    pub fn keys(&self) -> Vec<&str> {
        self.slots.keys(())
    }
}

/// Adds and removes rows of the editor presentation, items of its title and status bar and tools of its
/// scene pane on an [`App`].
pub trait EditorShellAppExt {
    /// Registers `row` in [`EditorRows`] under `key`.
    fn add_editor_row(&mut self, key: impl Into<String>, row: EditorRow) -> &mut Self;

    /// Removes the row under `key` from [`EditorRows`].
    fn remove_editor_row(&mut self, key: &str) -> &mut Self;

    /// Registers `item` in [`EditorStatusItems`] under `key`.
    fn add_editor_status_item(
        &mut self,
        key: impl Into<String>,
        item: EditorStatusItem,
    ) -> &mut Self;

    /// Removes the item under `key` from [`EditorStatusItems`].
    fn remove_editor_status_item(&mut self, key: &str) -> &mut Self;

    /// Registers `item` in [`EditorTitleItems`] under `key`.
    fn add_editor_title_item(&mut self, key: impl Into<String>, item: EditorTitleItem)
        -> &mut Self;

    /// Removes the item under `key` from [`EditorTitleItems`].
    fn remove_editor_title_item(&mut self, key: &str) -> &mut Self;

    /// Registers `tool` in [`ScenePaneTools`] under `key`.
    fn add_scene_pane_tool(&mut self, key: impl Into<String>, tool: ScenePaneTool) -> &mut Self;

    /// Removes the tool under `key` from [`ScenePaneTools`].
    fn remove_scene_pane_tool(&mut self, key: &str) -> &mut Self;
}

impl EditorShellAppExt for App {
    fn add_editor_row(&mut self, key: impl Into<String>, row: EditorRow) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorRows>()
            .insert(key, row);
        self
    }

    fn remove_editor_row(&mut self, key: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorRows>()
            .remove(key);
        self
    }

    fn add_editor_status_item(
        &mut self,
        key: impl Into<String>,
        item: EditorStatusItem,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorStatusItems>()
            .insert(key, item);
        self
    }

    fn remove_editor_status_item(&mut self, key: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorStatusItems>()
            .remove(key);
        self
    }

    fn add_editor_title_item(
        &mut self,
        key: impl Into<String>,
        item: EditorTitleItem,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorTitleItems>()
            .insert(key, item);
        self
    }

    fn remove_editor_title_item(&mut self, key: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EditorTitleItems>()
            .remove(key);
        self
    }

    fn add_scene_pane_tool(&mut self, key: impl Into<String>, tool: ScenePaneTool) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ScenePaneTools>()
            .insert(key, tool);
        self
    }

    fn remove_scene_pane_tool(&mut self, key: &str) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ScenePaneTools>()
            .remove(key);
        self
    }
}

/// The container of the rows at one position of the editor presentation.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorRowSlot(pub(crate) EditorRowPosition);

/// The container of the items on one side of the status bar.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct EditorStatusSlot(pub(crate) EditorStatusSide);

/// The container of the items at the right of the title bar.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct TitleItemSlot;

/// The container of the tools on one side of the scene pane header.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct ScenePaneToolSlot(pub(crate) ScenePaneToolSide);

pub(crate) fn build_scene_pane_tools(
    tools: Res<ScenePaneTools>,
    mut containers: Query<(Entity, Ref<ScenePaneToolSlot>, &mut BuiltSlots)>,
    mut focus: Option<ResMut<InputFocus>>,
    parents: Query<&ChildOf>,
    mut commands: Commands,
) {
    for (container, slot, mut built) in &mut containers {
        if tools.is_changed() || slot.is_added() {
            let built = &mut *built;
            rebuild(
                &tools.slots,
                slot.0,
                container,
                built,
                &mut focus,
                &parents,
                &mut commands,
            );
        }
    }
}

pub(crate) fn build_title_items(
    items: Res<EditorTitleItems>,
    mut containers: Query<(Entity, Ref<TitleItemSlot>, &mut BuiltSlots)>,
    mut focus: Option<ResMut<InputFocus>>,
    parents: Query<&ChildOf>,
    mut commands: Commands,
) {
    for (container, slot, mut built) in &mut containers {
        if items.is_changed() || slot.is_added() {
            let built = &mut *built;
            rebuild(
                &items.slots,
                (),
                container,
                built,
                &mut focus,
                &parents,
                &mut commands,
            );
        }
    }
}

pub(crate) fn build_rows(
    rows: Res<EditorRows>,
    mut containers: Query<(Entity, Ref<EditorRowSlot>, &mut BuiltSlots)>,
    mut focus: Option<ResMut<InputFocus>>,
    parents: Query<&ChildOf>,
    mut commands: Commands,
) {
    for (container, slot, mut built) in &mut containers {
        if rows.is_changed() || slot.is_added() {
            let built = &mut *built;
            rebuild(
                &rows.slots,
                slot.0,
                container,
                built,
                &mut focus,
                &parents,
                &mut commands,
            );
        }
    }
}

pub(crate) fn build_status_items(
    items: Res<EditorStatusItems>,
    mut containers: Query<(Entity, Ref<EditorStatusSlot>, &mut BuiltSlots)>,
    mut focus: Option<ResMut<InputFocus>>,
    parents: Query<&ChildOf>,
    mut commands: Commands,
) {
    for (container, slot, mut built) in &mut containers {
        if items.is_changed() || slot.is_added() {
            let built = &mut *built;
            rebuild(
                &items.slots,
                slot.0,
                container,
                built,
                &mut focus,
                &parents,
                &mut commands,
            );
        }
    }
}

impl core::fmt::Debug for EditorRows {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EditorRows")
            .field("above", &self.keys(EditorRowPosition::Above))
            .field("below", &self.keys(EditorRowPosition::Below))
            .finish()
    }
}

impl core::fmt::Debug for EditorStatusItems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EditorStatusItems")
            .field("left", &self.keys(EditorStatusSide::Left))
            .field("middle", &self.keys(EditorStatusSide::Middle))
            .field("right", &self.keys(EditorStatusSide::Right))
            .finish()
    }
}

impl core::fmt::Debug for ScenePaneTools {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScenePaneTools")
            .field("middle", &self.keys(ScenePaneToolSide::Middle))
            .field("right", &self.keys(ScenePaneToolSide::Right))
            .finish()
    }
}

impl core::fmt::Debug for EditorTitleItems {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EditorTitleItems")
            .field("keys", &self.keys())
            .finish()
    }
}

/// Shows a node only while the title bar or the scene pane header it is in has a width in this range,
/// in logical pixels. It is shown from `min` on and hidden from `max` on.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct HeaderBreakpoint {
    /// The smallest width at which the node is shown.
    pub min: f32,
    /// The width from which on the node is hidden.
    pub max: f32,
}

impl Default for HeaderBreakpoint {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: f32::INFINITY,
        }
    }
}

/// Marker for the row whose width counts for each [`HeaderBreakpoint`] in it.
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct HeaderRow;

pub(crate) fn fit_headers(
    mut nodes: Query<(Entity, &HeaderBreakpoint, &mut Node)>,
    headers: Query<&ComputedNode, With<HeaderRow>>,
    parents: Query<&ChildOf>,
) {
    for (entity, breakpoint, mut node) in &mut nodes {
        let header = parents
            .iter_ancestors(entity)
            .find_map(|parent| headers.get(parent).ok());
        let Some(header) = header.filter(|header| !header.is_empty()) else {
            continue;
        };
        let width = header.size().x * header.inverse_scale_factor;
        let display = match (breakpoint.min..breakpoint.max).contains(&width) {
            true => Display::Flex,
            false => Display::None,
        };
        if node.display != display {
            node.display = display;
        }
    }
}
