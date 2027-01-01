use crate::{
    history::find_direct_changes,
    resolve::{
        include_only, include_path, relationship, resolve, Include, Part, Resolved, SceneProblem,
    },
    InSceneList, SceneDocument, SceneNode, SceneTypes,
};
use alloc::{
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use bevy_app::{App, Plugin, SceneSpawnerSystems, SpawnScene};
use bevy_asset::{AssetPath, AssetServer, Assets};
use bevy_bsn::types::BsnEntry;
use bevy_ecs::{
    bundle::BundleScratch,
    entity::{EntityHashMap, EntityHashSet},
    prelude::*,
    reflect::{AppTypeRegistry, ReflectRelationshipTarget},
    system::SystemParam,
};
use bevy_reflect::ReflectFromPtr;
use bevy_scene::{ApplySceneError, BsnConverter, ResolvedScene, ResolvedSceneRoot, ScenePatch};
use core::any::TypeId;

/// Keeps the previews of open scenes up to date, and the [`Name`] of each entity of a scene equal to
/// its [`SceneNode::label`]. See the documentation of the crate.
#[derive(Default)]
pub struct SceneDocumentPlugin;

impl Plugin for SceneDocumentPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<PreviewStates>().add_systems(
            SpawnScene,
            (
                find_direct_changes,
                name_scene_entities,
                sync_previews.run_if(is_outdated),
            )
                .chain()
                .before(SceneSpawnerSystems::WorldInstanceSpawn),
        );
    }
}

/// Put on the root of an open scene to spawn a preview of it. The preview is despawned when this is
/// removed.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PreviewScene;

/// The entity of an open scene that this entity of a preview was spawned for. Entities that come from
/// an included scene or an asset do not have this, but one of their ancestors does.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = ScenePreviews)]
pub struct PreviewOf(pub Entity);

/// The entity in the preview that was spawned for this entity of an open scene.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = PreviewOf, linked_spawn)]
pub struct ScenePreviews(Vec<Entity>);

/// What is wrong with the entries of an entity of a scene. An entry with a problem is not in the
/// preview.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneProblems(pub Vec<SceneProblem>);

/// The relationship between two entities of a preview that comes from a scene list.
#[derive(Component, Clone, Copy, PartialEq, Eq)]
struct PreviewLink {
    target: Entity,
    relationship: TypeId,
}

/// What each entity of a scene looked like when its preview was updated last.
#[derive(Resource, Default)]
struct PreviewStates(EntityHashMap<PreviewState>);

struct PreviewState {
    node: SceneNode,
    parts: Vec<(TypeId, Vec<BsnEntry>)>,
    include: Option<Include>,
    types: Option<SceneTypes>,
}

/// The entity of an open scene that `entity` of a preview stands for: the one it or its nearest
/// ancestor was spawned for.
pub fn previewed_entity(world: &World, entity: Entity) -> Option<Entity> {
    let mut entity = entity;
    loop {
        if let Some(preview) = world.get::<PreviewOf>(entity) {
            return Some(preview.0);
        }
        entity = world.get::<ChildOf>(entity)?.parent();
    }
}

/// The entity in the preview that was spawned for `entity` of an open scene.
pub fn preview_of(world: &World, entity: Entity) -> Option<Entity> {
    world.get::<ScenePreviews>(entity)?.iter().next()
}

fn name_scene_entities(mut nodes: Query<(&SceneNode, &mut Name), Changed<SceneNode>>) {
    for (node, mut name) in &mut nodes {
        let label = node.label();
        if name.as_str() != label {
            name.set(label);
        }
    }
}

#[derive(SystemParam)]
struct SceneChanges<'w, 's> {
    changed: Query<
        'w,
        's,
        (),
        (
            With<SceneNode>,
            Or<(
                Changed<SceneNode>,
                Changed<InSceneList>,
                Changed<ChildOf>,
                Changed<Children>,
                Added<PreviewScene>,
            )>,
        ),
    >,
    parents: RemovedComponents<'w, 's, ChildOf>,
    nodes: RemovedComponents<'w, 's, SceneNode>,
    previews: RemovedComponents<'w, 's, ScenePreviews>,
    scenes: RemovedComponents<'w, 's, PreviewScene>,
}

fn is_outdated(
    mut changes: SceneChanges,
    states: Res<PreviewStates>,
    assets: Res<AssetServer>,
    patches: Res<Assets<ScenePatch>>,
    types: Option<Res<SceneTypes>>,
    is_part: Query<(), Or<(With<SceneNode>, With<PreviewLink>)>>,
) -> bool {
    let removed = changes
        .parents
        .read()
        .chain(changes.previews.read())
        .filter(|entity| is_part.contains(*entity))
        .count()
        + changes.nodes.read().count()
        + changes.scenes.read().count();
    let includes_changed = || {
        states.0.values().any(|state| {
            state.include.as_ref().is_some_and(|include| {
                let (scene, failure) = include.look_up(&assets, &patches);
                !include.is_same_scene(&scene) || include.failure != failure
            })
        })
    };
    removed > 0
        || !changes.changed.is_empty()
        || types.is_some_and(|types| types.is_changed())
        || includes_changed()
}

fn sync_previews(world: &mut World) {
    let roots = world
        .query_filtered::<Entity, (With<SceneDocument>, With<PreviewScene>, With<SceneNode>)>()
        .iter(world)
        .collect::<Vec<_>>();
    world.resource_scope(|world, mut states: Mut<PreviewStates>| {
        let mut sync = Sync {
            states: &mut states.0,
            seen: EntityHashSet::default(),
            replaced: Vec::new(),
        };
        for root in roots {
            sync.entity(world, root);
        }
        let Sync { seen, replaced, .. } = sync;
        let unused = world
            .query::<(Entity, &PreviewOf)>()
            .iter(world)
            .filter(|(_, preview)| !seen.contains(&preview.0))
            .map(|(entity, _)| entity)
            .collect::<Vec<_>>();
        for entity in replaced.into_iter().chain(unused) {
            if let Ok(entity) = world.get_entity_mut(entity) {
                entity.despawn();
            }
        }
        states.0.retain(|entity, _| {
            let is_used = seen.contains(entity);
            if !is_used && let Ok(mut entity) = world.get_entity_mut(*entity) {
                entity.remove::<SceneProblems>();
            }
            is_used
        });
    });
}

struct Sync<'a> {
    states: &'a mut EntityHashMap<PreviewState>,
    seen: EntityHashSet,
    /// Entities to despawn once the entities below them have moved to the new ones.
    replaced: Vec<Entity>,
}

impl Sync<'_> {
    /// Updates the preview of `scene` and of everything below it, and returns the entity of `scene`.
    fn entity(&mut self, world: &mut World, scene: Entity) -> Entity {
        self.seen.insert(scene);
        let preview = self.components(world, scene);
        let lists = scene_lists(world, scene);
        let children = world
            .get::<Children>(scene)
            .map(|children| children.to_vec())
            .unwrap_or_default();
        let mut hierarchy = Vec::new();
        for (list, relationship) in lists.into_iter().enumerate() {
            let Some(relationship) = relationship else {
                continue;
            };
            for child in &children {
                if world.get::<InSceneList>(*child) != Some(&InSceneList(list))
                    || world.get::<SceneNode>(*child).is_none()
                {
                    continue;
                }
                let child = self.entity(world, *child);
                link(world, child, preview, &relationship);
                if relationship.relationship_type_id() == TypeId::of::<ChildOf>() {
                    hierarchy.push(child);
                }
            }
        }
        sort_children(world, preview, &hierarchy);
        preview
    }

    fn components(&mut self, world: &mut World, scene: Entity) -> Entity {
        let existing = preview_of(world, scene);
        let node = world
            .get::<SceneNode>(scene)
            .expect("only entities of a scene are previewed");
        let state = self.states.get(&scene);
        let old_include = state.and_then(|state| state.include.as_ref());
        let include = find_include(world, node, old_include);
        let is_same_include = match (old_include, &include) {
            (Some(old), Some(new)) => old.is_same_scene(&new.scene),
            (None, None) => true,
            _ => false,
        };
        let is_same_failure = old_include.and_then(|include| include.failure.as_ref())
            == include
                .as_ref()
                .and_then(|include| include.failure.as_ref());
        let types = world.get_resource::<SceneTypes>();
        let is_same_types = match (state.and_then(|state| state.types.as_ref()), types) {
            (Some(old), Some(new)) => old.is_same(new),
            (None, None) => true,
            _ => false,
        };
        if let (Some(preview), Some(state)) = (existing, state)
            && is_same_include
            && is_same_types
            && is_same_failure
            && state.node == *node
        {
            return preview;
        }

        let types = types.cloned();
        let node = node.clone();
        let mut resolved = resolve(world, &node, include.as_ref());
        let written = |part: &Part| {
            let entries = part.entries.iter();
            let entries = entries.map(|entry| node.entries[*entry].node.clone());
            (part.component, entries.collect::<Vec<_>>())
        };
        let mut parts = resolved.parts.iter().map(written).collect::<Vec<_>>();
        let kept = existing.zip(state).filter(|(_, state)| {
            is_same_include
                && state
                    .parts
                    .iter()
                    .all(|(old, _)| parts.iter().any(|(new, _)| old == new))
        });
        let unusable = resolved.problems.len();
        let kept = kept.map(|(kept, state)| (kept, state.parts.clone()));
        let mut preview = None;
        if let Some((kept, old_parts)) = kept {
            let is_changed = |part: &Part| !old_parts.contains(&written(part));
            add_assets(world, &node, &mut resolved, is_changed);
            let mut failed = Vec::new();
            for (part, written) in resolved.parts.iter().zip(&parts) {
                if !old_parts.contains(written)
                    && world.get_entity(kept).is_ok()
                    && let Err(error) = apply_part(world, kept, part)
                {
                    failed.push(part_problem(&node, part, error.to_string()));
                }
            }
            let is_failed = |part: &Part| {
                let mut failed = failed.iter();
                failed.any(|problem| part.entries.contains(&problem.entry))
            };
            let is_whole = world.get_entity(kept).is_ok_and(|kept| {
                let mut parts = resolved.parts.iter();
                parts.all(|part| is_failed(part) || kept.contains_type_id(part.component))
            });
            if is_whole {
                resolved.problems.append(&mut failed);
                preview = Some(kept);
            }
        }
        if preview.is_none() {
            add_assets(world, &node, &mut resolved, |_| true);
        }
        let preview = preview.unwrap_or_else(|| {
            if let Some(existing) = existing
                && let Ok(mut entity) = world.get_entity_mut(existing)
            {
                entity.remove::<PreviewOf>();
                self.replaced.push(existing);
            }
            let (parts, problems) = (&resolved.parts, &mut resolved.problems);
            spawn(world, scene, &node, parts, include.as_ref(), problems)
        });
        let failed = resolved.problems[unusable..].iter();
        let failed = failed.map(|problem| problem.entry).collect::<Vec<_>>();
        for part in &resolved.parts {
            if part.entries.iter().any(|entry| failed.contains(entry)) {
                parts.retain(|(component, _)| *component != part.component);
            }
        }
        resolved.problems.sort_by_key(|problem| problem.entry);
        let problems = SceneProblems(resolved.problems);
        let mut entity = world.entity_mut(scene);
        if problems.0.is_empty() {
            entity.remove::<SceneProblems>();
        } else if entity.get::<SceneProblems>() != Some(&problems) {
            entity.insert(problems);
        }
        self.states.insert(
            scene,
            PreviewState {
                node,
                parts,
                include,
                types,
            },
        );
        preview
    }
}

/// The scene that a node includes, which starts loading if it is not in use yet.
fn find_include(world: &World, node: &SceneNode, old: Option<&Include>) -> Option<Include> {
    let path = include_path(node)?;
    let assets = world.resource::<AssetServer>();
    let new = |handle, failure| Include {
        path: path.to_string(),
        handle,
        scene: None,
        entries: Arc::default(),
        texts: Vec::new(),
        failure,
    };
    let mut include = match old.filter(|old| old.path == path) {
        Some(old) => old.clone(),
        None => match AssetPath::try_parse(path) {
            Ok(asset_path) => new(Some(assets.load(asset_path.into_owned())), None),
            Err(error) => new(None, Some(error.to_string())),
        },
    };
    include.update(assets, world.resource::<Assets<ScenePatch>>());
    Some(include)
}

/// The included scene that the preview of `scene` was spawned with, or the loaded one if it has no
/// preview yet.
pub(crate) fn include_of(world: &World, scene: Entity, node: &SceneNode) -> Option<Include> {
    let path = include_path(node)?;
    let shown = world
        .get_resource::<PreviewStates>()
        .and_then(|states| states.0.get(&scene)?.include.as_ref())
        .filter(|include| include.path == path);
    if let Some(include) = shown {
        return Some(include.clone());
    }
    let assets = world.get_resource::<AssetServer>()?;
    let handle = assets.get_handle(AssetPath::try_parse(path).ok()?)?;
    let mut include = Include {
        path: path.to_string(),
        handle: Some(handle),
        scene: None,
        entries: Arc::default(),
        texts: Vec::new(),
        failure: None,
    };
    include.update(assets, world.get_resource::<Assets<ScenePatch>>()?);
    Some(include)
}

/// The relationship of each scene list of `scene`, or `None` for one that is not known.
fn scene_lists(world: &World, scene: Entity) -> Vec<Option<ReflectRelationshipTarget>> {
    let Some(node) = world.get::<SceneNode>(scene) else {
        return Vec::new();
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut assets = world.resource::<AssetServer>();
    let converter = BsnConverter::new(&registry, &mut assets);
    node.lists()
        .map(|(_, path)| relationship(&converter, path).ok())
        .collect()
}

const DESPAWNED: &str = "The entity is despawned when this is added";

fn part_problem(node: &SceneNode, part: &Part, message: String) -> SceneProblem {
    let entry = *part.entries.last().expect("a part has an entry");
    SceneProblem {
        entry,
        message,
        location: node.entries[entry].location,
    }
}

/// Adds the assets that are written in the parts for which `is_used` returns true. A part whose asset cannot be added keeps
/// an empty handle for it.
fn add_assets(
    world: &mut World,
    node: &SceneNode,
    resolved: &mut Resolved,
    is_used: impl Fn(&Part) -> bool,
) {
    if resolved.values.is_empty() {
        return;
    }
    let registry = world.resource::<AppTypeRegistry>().clone();
    for part in resolved.parts.iter_mut().filter(|part| is_used(part)) {
        let from_ptr = registry
            .read()
            .get_type_data::<ReflectFromPtr>(part.template_type)
            .cloned();
        let Some(value) = from_ptr
            .as_ref()
            .and_then(|it| it.as_reflect_mut(part.template.as_any_mut()))
        else {
            continue;
        };
        let added = resolved.values.add(world, value.as_partial_reflect_mut());
        if let Err(message) = added {
            resolved.problems.push(part_problem(node, part, message));
        }
    }
}

fn apply(world: &mut World, entity: Entity, scene: ResolvedScene) -> Result<(), ApplySceneError> {
    let mut entity = world.entity_mut(entity);
    ResolvedSceneRoot { scene }.apply(&mut entity, &mut BundleScratch::default())
}

fn apply_part(world: &mut World, entity: Entity, part: &Part) -> Result<(), ApplySceneError> {
    let mut scene = ResolvedScene::default();
    scene.insert_erased_template(part.template_type, part.template.clone_template());
    apply(world, entity, scene)
}

/// Spawns a new entity for `scene`. If that fails, each part is added on its own, so that only those
/// with an error are missing.
fn spawn(
    world: &mut World,
    scene: Entity,
    node: &SceneNode,
    parts: &[Part],
    include: Option<&Include>,
    problems: &mut Vec<SceneProblem>,
) -> Entity {
    let mut whole = include_only(include);
    for part in parts {
        whole.insert_erased_template(part.template_type, part.template.clone_template());
    }
    let entity = world.spawn(PreviewOf(scene)).id();
    let is_applied = apply(world, entity, whole).is_ok();
    if is_applied && world.get_entity(entity).is_ok() {
        return entity;
    }

    let mut include = include;
    let mut parts = parts.iter().collect::<Vec<_>>();
    let mut old = entity;
    'again: loop {
        if let Ok(old) = world.get_entity_mut(old) {
            old.despawn();
        }
        let entity = world.spawn(PreviewOf(scene)).id();
        old = entity;
        if include.is_some() {
            let applied = apply(world, entity, include_only(include));
            if let Some(message) = failure(world, entity, applied) {
                problems.push(SceneProblem {
                    entry: 0,
                    message,
                    location: node.entries[0].location,
                });
                include = None;
                continue;
            }
        }
        let mut index = 0;
        while let Some(part) = parts.get(index) {
            let applied = apply_part(world, entity, part);
            let Some(message) = failure(world, entity, applied) else {
                index += 1;
                continue;
            };
            problems.push(part_problem(node, part, message));
            parts.remove(index);
            if world.get_entity(entity).is_err() {
                continue 'again;
            }
        }
        return entity;
    }
}

fn failure(world: &World, entity: Entity, applied: Result<(), ApplySceneError>) -> Option<String> {
    match applied {
        Err(error) => Some(error.to_string()),
        Ok(()) => (world.get_entity(entity).is_err()).then(|| DESPAWNED.to_string()),
    }
}

/// Relates `entity` to `target` as the scene list it is in says.
#[expect(
    unsafe_code,
    reason = "A relationship that is only known through reflection is written with a `BundleWriter`."
)]
fn link(
    world: &mut World,
    entity: Entity,
    target: Entity,
    relationship: &ReflectRelationshipTarget,
) {
    let link = PreviewLink {
        target,
        relationship: relationship.relationship_type_id(),
    };
    let Ok(linked) = world.get_entity(entity) else {
        return;
    };
    if world.get_entity(target).is_err() {
        return;
    }
    let old = linked.get::<PreviewLink>().copied();
    if old == Some(link) && linked.contains_type_id(link.relationship) {
        return;
    }
    if let Some(old) = old
        && old.relationship != link.relationship
        && let Some(old) = world.components().get_id(old.relationship)
    {
        world.entity_mut(entity).remove_by_id(old);
    }
    let mut scratch = BundleScratch::default();
    let mut writer = scratch.writer();
    // SAFETY: the relationship is registered in and written to the same world
    unsafe {
        relationship.push_relationship(&mut writer, &mut world.components_registrator(), target);
        writer.write(&mut world.entity_mut(entity));
    }
    if let Ok(mut entity) = world.get_entity_mut(entity) {
        entity.insert(link);
    }
}

/// Puts the children from the scene in its order, after those from an included scene.
fn sort_children(world: &mut World, entity: Entity, order: &[Entity]) {
    let place = |child: Entity| order.iter().position(|other| *other == child);
    let Some(children) = world.get::<Children>(entity) else {
        return;
    };
    if !children.iter().map(place).is_sorted() {
        world
            .get_mut::<Children>(entity)
            .expect("the entity has children")
            .sort_by_cached_key(|child| place(*child));
    }
}
