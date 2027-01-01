use crate::{scene_root, InSceneList, SceneDocument, SceneNode};
use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use bevy_bsn::{parse_stream::MAX_NESTING, print::PrintError, types::BsnRoot};
use bevy_ecs::{
    change_detection::{DetectChanges, Tick},
    entity::{EntityHashMap, EntityHashSet},
    lifecycle::HookContext,
    prelude::*,
    system::SystemChangeTick,
    world::DeferredWorld,
};
use bevy_platform::sync::atomic::{AtomicU64, Ordering};
use core::mem;
use thiserror::Error;

/// The steps of an open scene that can be undone and redone, on its root. It is dropped with the
/// scene.
///
/// [`edit_scene`] adds a step. An entity that is taken out of the scene with
/// [`detach_scene_entity`](crate::detach_scene_entity) is not despawned while a step can bring it
/// back, so it keeps its id and its other components.
#[derive(Component)]
#[component(on_remove = despawn_unused_entities)]
pub struct SceneHistory {
    steps: Vec<Step>,
    /// How many of the steps are done.
    position: usize,
    /// The position at which the scene was saved, while it can be reached.
    saved: Option<usize>,
    /// The interactions that go on, and the position of the step of each.
    gestures: Vec<(Gesture, usize)>,
    /// The scene as it was after the last edit.
    known: Option<Snapshot>,
    /// The scene as it was before each edit that is being made now.
    editing: Vec<Snapshot>,
    /// The entities that were taken out of the scene during the edit that is being made now.
    detached: Vec<Entity>,
}

/// A step of a [`SceneHistory`]. Those of all scenes are ordered by when they were first made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SceneStep(u64);

impl SceneStep {
    fn new() -> Self {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        Self(COUNT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The entity and the name of an interaction, see [`SceneEdit::in_gesture`].
type Gesture = (Entity, String);

/// Why [`edit_scene`] took back an edit: the scene could not be saved and opened again after it.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
#[error("The scene could not be saved after this: {0}")]
pub struct RefusedEdit(pub String);

impl From<RefusedEdit> for String {
    fn from(refused: RefusedEdit) -> Self {
        refused.to_string()
    }
}

/// What an edit of a scene is called, and which interaction it is part of. See [`edit_scene`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneEdit {
    label: String,
    gesture: Option<Gesture>,
}

impl SceneEdit {
    /// An edit with the name of its step, such as "Move Lamp".
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            gesture: None,
        }
    }

    /// Adds the edit to the step that has the same `entity` and `gesture`, so that a drag is one step.
    /// Another gesture can go on at the same time if it changes other entities. The step ends at an
    /// edit without a gesture and with [`end_scene_gesture`].
    pub fn in_gesture(mut self, entity: Entity, gesture: impl Into<String>) -> Self {
        self.gesture = Some((entity, gesture.into()));
        self
    }
}

/// Finds the entities of a scene that are selected in a tool. If there is one, each step keeps the
/// selection from before and after it.
#[derive(Resource, Clone, Copy, Debug)]
pub struct SceneSelection(pub fn(&World) -> Vec<Entity>);

/// What [`undo_scene_edit`] or [`redo_scene_edit`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneTravel {
    /// The name of the step.
    pub label: String,
    /// The entities in the scene that were changed or brought back.
    pub changed: Vec<Entity>,
    /// The entities that were selected on this side of the step, if there was a [`SceneSelection`].
    pub selected: Option<Vec<Entity>>,
}

struct Step {
    id: SceneStep,
    label: String,
    changes: Vec<Change>,
    selected: Option<[Vec<Entity>; 2]>,
}

/// An entity before and after a step, or `None` where it is not in the scene.
struct Change {
    entity: Entity,
    before: Option<Arc<NodeState>>,
    after: Option<Arc<NodeState>>,
}

#[derive(Clone, PartialEq)]
struct NodeState {
    node: SceneNode,
    /// The entities in the scene lists, sorted by their list.
    children: Vec<(usize, Entity)>,
    /// The [`Bsn::nesting`](bevy_bsn::types::Bsn::nesting) of the node.
    nesting: usize,
}

#[derive(Clone)]
struct Snapshot {
    nodes: EntityHashMap<Arc<NodeState>>,
    /// The [`Bsn::nesting`](bevy_bsn::types::Bsn::nesting) of the whole scene.
    nesting: usize,
    tick: Tick,
}

impl Default for SceneHistory {
    fn default() -> Self {
        Self {
            steps: Vec::new(),
            position: 0,
            saved: Some(0),
            gestures: Vec::new(),
            known: None,
            editing: Vec::new(),
            detached: Vec::new(),
        }
    }
}

impl SceneHistory {
    /// The name of the step that would be undone.
    pub fn undo_label(&self) -> Option<&str> {
        let step = self.steps.get(self.position.checked_sub(1)?)?;
        Some(&step.label)
    }

    /// The name of the step that would be redone.
    pub fn redo_label(&self) -> Option<&str> {
        self.steps.get(self.position).map(|step| &*step.label)
    }

    /// The step that would be undone.
    pub fn last_step(&self) -> Option<SceneStep> {
        let step = self.steps.get(self.position.checked_sub(1)?)?;
        Some(step.id)
    }

    /// The step that would be redone.
    pub fn next_step(&self) -> Option<SceneStep> {
        self.steps.get(self.position).map(|step| step.id)
    }

    /// Whether `step` is part of the scene as it is now, and not undone.
    pub fn is_done(&self, step: SceneStep) -> bool {
        self.steps[..self.position]
            .iter()
            .any(|done| done.id == step)
    }

    /// The names of all steps, from the first to the last, and how many of them are done.
    pub fn steps(&self) -> (impl Iterator<Item = &str>, usize) {
        (self.steps.iter().map(|step| &*step.label), self.position)
    }

    /// Whether the scene is another one than when it was opened or [`mark_scene_saved`] was called.
    /// Undoing back to that point counts as saved. A change that was made without [`edit_scene`] counts
    /// from the next update of the app on.
    pub fn is_unsaved(&self) -> bool {
        self.saved != Some(self.position)
    }

    /// Finds changes that were made since the last edit without [`edit_scene`]. They become a step of
    /// their own, or part of the edit that is being made.
    fn catch_up(&mut self, world: &mut World, root: Entity) {
        let now = Snapshot::take(world, root, self.known.as_ref());
        let changes = self
            .known
            .as_ref()
            .map(|known| changes(known, &now))
            .unwrap_or_default();
        self.known = Some(now);
        if self.editing.is_empty() && !changes.is_empty() {
            self.push(world, SceneEdit::new("Edit Scene"), changes, None);
        }
    }

    fn push(
        &mut self,
        world: &mut World,
        edit: SceneEdit,
        changes: Vec<Change>,
        selected: Option<[Vec<Entity>; 2]>,
    ) {
        let dropped = self.steps.split_off(self.position);
        let mut unused = entities_of(&dropped);
        if self.saved > Some(self.position) {
            self.saved = None;
        }
        let continued = self.continued(&edit, &changes);
        if edit.gesture.is_none() {
            self.gestures.clear();
        }
        match continued {
            Some(index) => {
                let step = &mut self.steps[index];
                unused.extend(step.changes.iter().map(|change| change.entity));
                step.add(changes, selected);
                if step.changes.is_empty() {
                    self.remove(index);
                }
            }
            None => {
                if let Some(gesture) = edit.gesture {
                    self.gestures.retain(|(known, _)| *known != gesture);
                    self.gestures.push((gesture, self.steps.len()));
                }
                self.steps.push(Step {
                    id: SceneStep::new(),
                    label: edit.label,
                    changes,
                    selected,
                });
            }
        }
        self.position = self.steps.len();
        self.despawn_unused(world, unused);
    }

    /// Removes a step that the scene does not differ by.
    fn remove(&mut self, index: usize) -> Step {
        self.gestures.retain(|(_, step)| *step != index);
        for (_, step) in &mut self.gestures {
            *step -= usize::from(*step > index);
        }
        self.steps.remove(index)
    }

    /// The step that an edit is added to: that of its gesture, unless a later step changes one of the
    /// same entities.
    fn continued(&self, edit: &SceneEdit, changes: &[Change]) -> Option<usize> {
        let gesture = edit.gesture.as_ref()?;
        let (_, index) = self.gestures.iter().find(|(known, _)| known == gesture)?;
        let later = entities_of(self.steps.get(index + 1..)?);
        let mut changes = changes.iter();
        (!changes.any(|change| later.contains(&change.entity))).then_some(*index)
    }

    /// Despawns those of `entities` that are not in the scene and that no step can bring back.
    fn despawn_unused(&self, world: &mut World, mut entities: EntityHashSet) {
        for entity in entities_of(&self.steps) {
            entities.remove(&entity);
        }
        for entity in entities {
            if !self.is_known(entity)
                && let Ok(entity) = world.get_entity_mut(entity)
            {
                entity.despawn();
            }
        }
    }

    /// Despawns those of `detached`, and of the entities below them, that no step can bring back.
    fn despawn_detached(&self, world: &mut World, detached: Vec<Entity>) {
        let mut unused = Vec::new();
        let mut open = detached;
        let kept = entities_of(&self.steps);
        while let Some(entity) = open.pop() {
            let Ok(entity_ref) = world.get_entity(entity) else {
                continue;
            };
            let is_part = entity_ref.contains::<SceneNode>();
            if !is_part || self.is_known(entity) || scene_root(world, entity).is_some() {
                continue;
            }
            if kept.contains(&entity) {
                world.entity_mut(entity).remove::<ChildOf>();
                continue;
            }
            open.extend(world.get::<Children>(entity).into_iter().flatten());
            unused.push(entity);
        }
        for entity in unused {
            if let Ok(entity) = world.get_entity_mut(entity) {
                entity.despawn();
            }
        }
    }

    fn is_known(&self, entity: Entity) -> bool {
        let known = self.known.iter().chain(&self.editing);
        known
            .into_iter()
            .any(|scene| scene.nodes.contains_key(&entity))
    }

    /// Changes the entities in the scene to `targets`, starting from [`Self::known`]. Returns the
    /// entities that are in the scene afterwards.
    fn restore(
        &mut self,
        world: &mut World,
        mut targets: Vec<(Entity, Option<Arc<NodeState>>)>,
    ) -> Vec<Entity> {
        let new_ids = targets
            .iter()
            .filter(|(entity, state)| state.is_some() && world.get_entity(*entity).is_err())
            .map(|(entity, _)| *entity)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|entity| (entity, world.spawn_empty().id()))
            .collect::<EntityHashMap<_>>();
        if !new_ids.is_empty() {
            self.replace_ids(&new_ids);
            for (entity, state) in &mut targets {
                replace_id(entity, &new_ids);
                replace_state_ids(state, &new_ids);
            }
        }

        write_states(world, &targets);

        let mut nodes = self.known.take().map(|known| known.nodes);
        let nodes = nodes.get_or_insert_default();
        let mut changed = Vec::new();
        for (entity, state) in targets {
            match state {
                Some(state) => {
                    nodes.insert(entity, state);
                    changed.push(entity);
                }
                None => {
                    nodes.remove(&entity);
                }
            }
        }
        self.known = Some(Snapshot {
            nodes: mem::take(nodes),
            nesting: 0,
            tick: next_tick(world),
        });
        changed.sort_unstable();
        changed
    }

    fn replace_ids(&mut self, ids: &EntityHashMap<Entity>) {
        for step in &mut self.steps {
            for change in &mut step.changes {
                replace_id(&mut change.entity, ids);
                replace_state_ids(&mut change.before, ids);
                replace_state_ids(&mut change.after, ids);
            }
            for entity in step.selected.iter_mut().flatten().flatten() {
                replace_id(entity, ids);
            }
        }
        for scene in self.known.iter_mut().chain(&mut self.editing) {
            for (mut entity, state) in mem::take(&mut scene.nodes) {
                let mut state = Some(state);
                replace_id(&mut entity, ids);
                replace_state_ids(&mut state, ids);
                scene.nodes.extend(state.map(|state| (entity, state)));
            }
        }
    }
}

impl Step {
    fn add(&mut self, changes: Vec<Change>, selected: Option<[Vec<Entity>; 2]>) {
        for change in changes {
            match self
                .changes
                .iter_mut()
                .find(|known| known.entity == change.entity)
            {
                Some(known) => known.after = change.after,
                None => self.changes.push(change),
            }
        }
        self.changes.retain(|change| change.before != change.after);
        if let (Some([_, last]), Some([_, now])) = (&mut self.selected, selected) {
            *last = now;
        }
    }
}

impl Snapshot {
    /// Reads the scene. What did not change since `old` is shared with it.
    fn take(world: &mut World, root: Entity, old: Option<&Snapshot>) -> Self {
        let now = world.change_tick();
        let mut nodes = EntityHashMap::default();
        let mut nesting = 0;
        let mut open = Vec::from([(root, 0)]);
        while let Some((entity, depth)) = open.pop() {
            let Some(node) = world
                .get_entity(entity)
                .ok()
                .and_then(|entity| entity.get_ref::<SceneNode>())
            else {
                continue;
            };
            let children = placed_children(world, entity);
            open.extend(children.iter().map(|(_, child)| (*child, depth + 1)));
            let same = old.and_then(|old| {
                old.nodes.get(&entity).filter(|state| {
                    let is_changed = node.last_changed().is_newer_than(old.tick, now);
                    state.children == children && (!is_changed || state.node == *node)
                })
            });
            let state = same.cloned().unwrap_or_else(|| {
                Arc::new(NodeState {
                    node: SceneNode::clone(&node),
                    children,
                    nesting: node.nesting(),
                })
            });
            nesting = nesting.max(depth + state.nesting);
            nodes.insert(entity, state);
        }
        Self {
            nodes,
            nesting,
            tick: next_tick(world),
        }
    }
}

/// Starts a new tick, so that every later change is newer than the returned one.
fn next_tick(world: &mut World) -> Tick {
    let now = world.change_tick();
    world.increment_change_tick();
    now
}

fn placed_children(world: &World, entity: Entity) -> Vec<(usize, Entity)> {
    let children = world.get::<Children>(entity).into_iter().flatten();
    let mut placed = children
        .copied()
        .filter(|child| world.get::<SceneNode>(*child).is_some())
        .filter_map(|child| Some((world.get::<InSceneList>(child)?.0, child)))
        .collect::<Vec<_>>();
    placed.sort_by_key(|(list, _)| *list);
    placed
}

fn changes(before: &Snapshot, after: &Snapshot) -> Vec<Change> {
    let old = before.nodes.iter().map(|(entity, state)| Change {
        entity: *entity,
        before: Some(state.clone()),
        after: after.nodes.get(entity).cloned(),
    });
    let new = after
        .nodes
        .iter()
        .filter(|(entity, _)| !before.nodes.contains_key(*entity))
        .map(|(entity, state)| Change {
            entity: *entity,
            before: None,
            after: Some(state.clone()),
        });
    let is_same = |change: &Change| match (&change.before, &change.after) {
        (Some(before), Some(after)) => Arc::ptr_eq(before, after) || before == after,
        _ => false,
    };
    old.chain(new).filter(|change| !is_same(change)).collect()
}

fn entities_of(steps: &[Step]) -> EntityHashSet {
    let changes = steps.iter().flat_map(|step| &step.changes);
    changes.map(|change| change.entity).collect()
}

fn replace_id(entity: &mut Entity, ids: &EntityHashMap<Entity>) {
    if let Some(new) = ids.get(entity) {
        *entity = *new;
    }
}

fn replace_state_ids(state: &mut Option<Arc<NodeState>>, ids: &EntityHashMap<Entity>) {
    if let Some(state) = state
        && state
            .children
            .iter()
            .any(|(_, child)| ids.contains_key(child))
    {
        for (_, child) in &mut Arc::make_mut(state).children {
            replace_id(child, ids);
        }
    }
}

/// Writes only what differs, so that only the previews of these entities are updated.
fn write_states(world: &mut World, states: &[(Entity, Option<Arc<NodeState>>)]) {
    let parent_of = |world: &World, entity| world.get::<ChildOf>(entity).map(ChildOf::parent);
    let placed = || {
        states.iter().flat_map(|(parent, state)| {
            let children = state.iter().flat_map(|state| &state.children);
            children.map(|(list, child)| (*parent, *list, *child))
        })
    };
    for (entity, state) in states {
        if state.is_none()
            && let Ok(mut entity) = world.get_entity_mut(*entity)
        {
            entity.remove::<(ChildOf, InSceneList)>();
        }
    }
    for (parent, _, child) in placed() {
        if parent_of(world, child).is_some_and(|old| old != parent) {
            world.entity_mut(child).remove::<ChildOf>();
        }
    }
    for (entity, state) in states {
        if let Some(state) = state
            && world.get::<SceneNode>(*entity) != Some(&state.node)
        {
            world.entity_mut(*entity).insert(state.node.clone());
        }
    }
    for (parent, list, child) in placed() {
        if world.get::<InSceneList>(child) != Some(&InSceneList(list)) {
            world.entity_mut(child).insert(InSceneList(list));
        }
        if parent_of(world, child) != Some(parent) {
            world.entity_mut(child).insert(ChildOf(parent));
        }
    }
    for (parent, state) in states {
        let Some(state) = state else {
            continue;
        };
        let place = |child: Entity| state.children.iter().position(|(_, other)| *other == child);
        if let Some(mut children) = world.get_mut::<Children>(*parent)
            && !children.iter().map(place).is_sorted()
        {
            children.sort_by_cached_key(|child| place(*child));
        }
    }
}

fn despawn_unused_entities(mut world: DeferredWorld, context: HookContext) {
    let Some(history) = world.get::<SceneHistory>(context.entity) else {
        return;
    };
    let unused = entities_of(&history.steps)
        .into_iter()
        .filter(|entity| !history.is_known(*entity))
        .collect::<Vec<_>>();
    let mut commands = world.commands();
    for entity in unused {
        commands.entity(entity).try_despawn();
    }
}

/// Notes a change that was made without [`edit_scene`], so that [`SceneHistory::is_unsaved`] knows.
pub(crate) fn find_direct_changes(
    changed: Query<
        (
            Entity,
            Ref<SceneNode>,
            Option<Ref<Children>>,
            Option<Ref<InSceneList>>,
        ),
        Or<(Changed<SceneNode>, Changed<Children>, Changed<InSceneList>)>,
    >,
    mut emptied: RemovedComponents<Children>,
    nodes: Query<(), With<SceneNode>>,
    parents: Query<&ChildOf>,
    scenes: Query<&SceneHistory, With<SceneDocument>>,
    ticks: SystemChangeTick,
    mut commands: Commands,
) {
    let changed = changed.iter().filter_map(|(entity, node, children, list)| {
        let root = parents.root_ancestor(entity);
        let known = scenes.get(root).ok()?.known.as_ref()?.tick;
        let is_new = |tick: Tick| tick.is_newer_than(known, ticks.this_run());
        let is_changed = is_new(node.last_changed())
            || children.is_some_and(|children| is_new(children.last_changed()))
            || list.is_some_and(|list| is_new(list.last_changed()));
        is_changed.then_some(root)
    });
    let emptied = emptied.read().filter(|entity| nodes.contains(*entity));
    let emptied = emptied.map(|entity| parents.root_ancestor(entity));
    let roots = changed.chain(emptied).collect::<EntityHashSet>();
    for root in roots.into_iter().filter(|root| scenes.contains(*root)) {
        commands.queue(move |world: &mut World| {
            if world.get::<SceneNode>(root).is_some() {
                let mut history = take_out(world, root);
                history.catch_up(world, root);
                put_back(world, root, history);
            }
        });
    }
}

/// Keeps `entity`, which was taken out of the scene of `root`, in mind until the edit that is being
/// made ends.
pub(crate) fn note_detached(world: &mut World, root: Entity, entity: Entity) {
    if let Some(mut history) = world.get_mut::<SceneHistory>(root)
        && !history.editing.is_empty()
    {
        history.detached.push(entity);
    }
}

/// Takes the history out while the world is changed. [`put_back`] has to follow.
fn take_out(world: &mut World, root: Entity) -> SceneHistory {
    let mut root = world.entity_mut(root);
    let history = root.get_mut::<SceneHistory>();
    history
        .map(|mut history| mem::take(&mut *history))
        .unwrap_or_default()
}

fn put_back(world: &mut World, root: Entity, history: SceneHistory) {
    let mut root = world.entity_mut(root);
    match root.get_mut::<SceneHistory>() {
        Some(mut empty) => *empty = history,
        None => {
            root.insert(history);
        }
    }
}

/// Changes the open scene that `entity` is part of, and adds one step to its [`SceneHistory`] for all
/// that `change` does to it. If `change` fails, or if the scene has no text that can be read again
/// afterwards, what it did to the scene is taken back and there is no step.
///
/// An edit inside of another one becomes part of the step of the outer one. If it fails, only what it
/// did itself is taken back. Changes to anything but the scene are not kept in a step.
///
/// If `entity` is not part of an open scene, `change` only runs.
pub fn edit_scene<R, E: From<RefusedEdit>>(
    world: &mut World,
    entity: Entity,
    edit: SceneEdit,
    change: impl FnOnce(&mut World) -> Result<R, E>,
) -> Result<R, E> {
    let Some(root) = scene_root(world, entity) else {
        return change(world);
    };
    let selection = world.get_resource::<SceneSelection>().copied();
    let selected = |world: &World| selection.map(|selection| selection.0(world));
    let selected_before = selected(world);

    let mut history = take_out(world, root);
    history.catch_up(world, root);
    history.editing.extend(history.known.clone());
    put_back(world, root, history);

    let mut result = change(world);
    world.flush();

    if world.get::<SceneNode>(root).is_none() {
        return result;
    }
    let mut history = take_out(world, root);
    let after = Snapshot::take(world, root, history.known.as_ref());
    let Some(before) = history.editing.pop() else {
        put_back(world, root, history);
        return result;
    };
    let changes = changes(&before, &after);
    if result.is_ok()
        && let Err(error) = check_text(&before, &after, &changes)
    {
        result = Err(RefusedEdit(error.to_string()).into());
    }
    history.known = Some(after);
    if result.is_err() {
        let added = changes.iter().filter(|change| change.before.is_none());
        let added = added.map(|change| change.entity).collect();
        let targets = changes.into_iter();
        history.restore(
            world,
            targets
                .map(|change| (change.entity, change.before))
                .collect(),
        );
        history.despawn_unused(world, added);
    } else if history.editing.is_empty() && !changes.is_empty() {
        let selected = selected_before.zip(selected(world)).map(<[_; 2]>::from);
        history.push(world, edit, changes, selected);
    }
    if history.editing.is_empty() {
        let detached = mem::take(&mut history.detached);
        history.despawn_detached(world, detached);
    }
    put_back(world, root, history);
    result
}

/// Checks that the changed entities can be printed, and that the scene is not nested too deep. An
/// entity that could not be printed before does not have to be.
fn check_text(before: &Snapshot, after: &Snapshot, changes: &[Change]) -> Result<(), PrintError> {
    if after.nesting > MAX_NESTING && after.nesting > before.nesting {
        return Err(PrintError::TooDeep);
    }
    for change in changes {
        let print = |state: &Option<Arc<NodeState>>| match state {
            Some(state) => BsnRoot(state.node.0.clone()).to_text().map(|_| ()),
            None => Ok(()),
        };
        if let Err(error) = print(&change.after)
            && print(&change.before).is_ok()
        {
            return Err(error);
        }
    }
    Ok(())
}

/// Takes back the last step of the scene that `root` is the root of. Returns `None` if there is none,
/// or while the scene is being edited.
pub fn undo_scene_edit(world: &mut World, root: Entity) -> Option<SceneTravel> {
    travel(world, root, true)
}

/// Makes the last step that was undone again. Returns `None` if there is none, or while the scene is
/// being edited.
pub fn redo_scene_edit(world: &mut World, root: Entity) -> Option<SceneTravel> {
    travel(world, root, false)
}

fn travel(world: &mut World, root: Entity, back: bool) -> Option<SceneTravel> {
    if !world.get::<SceneHistory>(root)?.editing.is_empty() {
        return None;
    }
    let mut history = take_out(world, root);
    history.catch_up(world, root);
    history.gestures.clear();
    let index = match back {
        true => history.position.checked_sub(1),
        false => Some(history.position),
    };
    let targets = index.and_then(|index| {
        let side = |change: &Change| match back {
            true => (change.entity, change.before.clone()),
            false => (change.entity, change.after.clone()),
        };
        let step = history.steps.get(index)?;
        Some((index, step.changes.iter().map(side).collect()))
    });
    let travelled = targets.map(|(index, targets)| {
        let changed = history.restore(world, targets);
        history.position = if back { index } else { index + 1 };
        let step = &history.steps[index];
        SceneTravel {
            label: step.label.clone(),
            changed,
            selected: step.selected.as_ref().map(|[before, after]| match back {
                true => before.clone(),
                false => after.clone(),
            }),
        }
    });
    put_back(world, root, history);
    travelled
}

/// Ends the step of an interaction, so that the next edit adds a new one. See
/// [`SceneEdit::in_gesture`].
pub fn end_scene_gesture(world: &mut World, root: Entity) {
    if let Some(mut history) = world.get_mut::<SceneHistory>(root)
        && !history.gestures.is_empty()
    {
        history.gestures.clear();
    }
}

/// Takes back what an interaction has changed so far, and removes its step. The interaction can go on.
/// See [`SceneEdit::in_gesture`].
///
/// Returns `false` if it has changed nothing, or if a later step changed one of the same entities.
pub fn restore_scene_gesture(world: &mut World, entity: Entity, gesture: &str) -> bool {
    let Some(root) = scene_root(world, entity) else {
        return false;
    };
    let is_edited = |history: &SceneHistory| !history.editing.is_empty();
    if world.get(root).is_none_or(is_edited) {
        return false;
    }
    let mut history = take_out(world, root);
    history.catch_up(world, root);
    let mut gestures = history.gestures.iter();
    let index = gestures
        .find(|((of, name), _)| *of == entity && name == gesture)
        .map(|(_, index)| *index);
    let index = index.filter(|index| {
        let later = entities_of(&history.steps[index + 1..]);
        let mut changes = history.steps[*index].changes.iter();
        !changes.any(|change| later.contains(&change.entity))
    });
    if let Some(index) = index {
        let step = history.remove(index);
        let unused = entities_of(core::slice::from_ref(&step));
        let targets = step.changes.into_iter();
        history.restore(
            world,
            targets
                .map(|change| (change.entity, change.before))
                .collect(),
        );
        history.position = history.steps.len();
        history.despawn_unused(world, unused);
    }
    put_back(world, root, history);
    index.is_some()
}

/// Drops the steps of the scene, and makes the scene as it is now the one that [`SceneHistory::is_unsaved`]
/// compares with.
pub fn forget_scene_steps(world: &mut World, root: Entity) {
    if world.get::<SceneNode>(root).is_none() {
        return;
    }
    let mut history = take_out(world, root);
    history.catch_up(world, root);
    let unused = entities_of(&history.steps);
    history.steps.clear();
    history.gestures.clear();
    history.position = 0;
    history.saved = Some(0);
    history.despawn_unused(world, unused);
    put_back(world, root, history);
}

/// Makes the scene as it is now the one that [`SceneHistory::is_unsaved`] compares with.
pub fn mark_scene_saved(world: &mut World, root: Entity) {
    if world.get::<SceneNode>(root).is_none() {
        return;
    }
    let mut history = take_out(world, root);
    history.catch_up(world, root);
    history.gestures.clear();
    history.saved = Some(history.position);
    put_back(world, root, history);
}
