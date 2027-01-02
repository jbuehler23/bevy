use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use bevy_bsn::{
    lex::LexError,
    parse_stream::{ParseError, ParseStream},
    print::PrintError,
    span::Span,
    types::{
        Bsn, BsnEntry, BsnRoot, BsnScene, BsnSceneList, BsnSceneListItems, Commented, Location,
        Path,
    },
};
use bevy_derive::{Deref, DerefMut};
use bevy_ecs::{entity::EntityHashSet, prelude::*};
use bevy_platform::collections::{HashMap, HashSet};
use core::mem;
use thiserror::Error;

use crate::{history::note_detached, mark_scene_saved, AssetDocument, RefusedEdit, SceneHistory};

/// An entity of an open scene, with the entries it is written with.
///
/// The scene lists in the entries are empty here. The entities of a list are children of this entity
/// with the [`InSceneList`] component.
#[derive(Component, Clone, Debug, PartialEq, Deref, DerefMut)]
#[require(Name)]
pub struct SceneNode(pub Commented<Bsn>);

/// The list of its parent that an entity of a scene is written in, counted among the
/// [`BsnEntry::RelatedSceneList`] entries of the parent.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InSceneList(pub usize);

/// Marker for the entity at the root of an open scene.
#[derive(Component, Clone, Copy, Debug, Default)]
#[require(SceneHistory)]
pub struct SceneDocument;

/// Where an entity is written in a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScenePlace {
    /// The entity that has the list.
    pub parent: Entity,
    /// The list, see [`InSceneList`].
    pub list: usize,
    /// The position in the list.
    pub index: usize,
}

/// The text is not a scene.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
#[error("{message}")]
pub struct OpenSceneError {
    /// What is wrong.
    pub message: String,
    /// Where it is in the text.
    pub location: Location,
}

impl From<RefusedEdit> for OpenSceneError {
    fn from(refused: RefusedEdit) -> Self {
        Self {
            message: refused.to_string(),
            location: Location { line: 1, column: 1 },
        }
    }
}

/// Why an entity cannot be placed in a scene.
#[derive(Error, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// The entity has no [`SceneNode`].
    #[error("{0} is not an entity of a scene")]
    NotInScene(Entity),
    /// The new parent is the entity itself or below it.
    #[error("An entity cannot be placed below itself")]
    BelowItself,
    /// The new parent is in another open scene.
    #[error("An entity cannot be moved into another scene")]
    OtherScene,
    /// The parent has no such list.
    #[error("The entity has no scene list {0}")]
    MissingList(usize),
}

/// Why text cannot be pasted into a scene.
#[derive(Error, Clone, Debug, PartialEq, Eq)]
pub enum PasteError {
    /// The text is not a scene.
    #[error("The text is not a scene: {0}")]
    NotAScene(#[from] OpenSceneError),
    /// There is no such place.
    #[error(transparent)]
    Place(#[from] PlaceError),
}

/// Why an entity of a scene cannot be renamed.
#[derive(Error, Clone, Debug, PartialEq)]
pub enum RenameError {
    /// The entity has no [`SceneNode`].
    #[error("{0} is not an entity of a scene")]
    NotInScene(Entity),
    /// The name cannot be written.
    #[error(transparent)]
    Unwritable(#[from] PrintError),
}

impl SceneNode {
    /// The name in the entries.
    pub fn name(&self) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.node {
                BsnEntry::Name(name) => Some(name.0.as_str()),
                _ => None,
            })
    }

    /// A name to show for the entity: its own, or else that of a component or an included scene.
    pub fn label(&self) -> String {
        if let Some(name) = self.name() {
            return name.to_string();
        }
        let types = || {
            self.entries.iter().filter_map(|entry| match &entry.node {
                BsnEntry::FromTemplatePatch(patch) => type_name(&patch.path),
                _ => None,
            })
        };
        let include = self.entries.iter().find_map(|entry| match &entry.node {
            BsnEntry::CachedScene(BsnScene::Asset(path)) => path.0.rsplit('/').next(),
            _ => None,
        });
        types()
            .find(|name| !matches!(*name, "Transform" | "Visibility"))
            .or(include)
            .or_else(|| types().next())
            .unwrap_or("Entity")
            .to_string()
    }

    /// The scene lists, with their position among the entries.
    pub fn lists(&self) -> impl Iterator<Item = (usize, &Path)> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| match &entry.node {
                BsnEntry::RelatedSceneList {
                    relationship_target_path,
                    ..
                } => Some((index, relationship_target_path)),
                _ => None,
            })
    }
}

/// The type a path names. The path can end with a variant.
fn type_name(path: &Path) -> Option<&str> {
    let mut names = path.segments.iter().map(|segment| segment.ident.0.as_str());
    names
        .clone()
        .find(|name| name.starts_with(char::is_uppercase))
        .or_else(|| names.next_back())
}

/// Spawns the scene in `text` and returns its root, which has the [`SceneDocument`] component.
pub fn open_scene(world: &mut World, text: &str) -> Result<Entity, OpenSceneError> {
    let root = spawn_scene_text(world, text)?;
    world.entity_mut(root).insert(SceneDocument);
    mark_scene_saved(world, root);
    Ok(root)
}

/// Spawns the entities of the scene in `text` without a place in an open scene.
/// [`move_scene_entity`] gives them one.
pub fn spawn_scene_text(world: &mut World, text: &str) -> Result<Entity, OpenSceneError> {
    Ok(spawn_scene_entity(world, parse_scene(text)?))
}

pub(crate) fn parse_scene(text: &str) -> Result<Commented<Bsn>, OpenSceneError> {
    let BsnRoot(bsn) = ParseStream::from(Span::from(text))
        .parse::<BsnRoot>()
        .map_err(|error| OpenSceneError {
            location: error_location(&error).unwrap_or_else(|| end_of(text)),
            message: error.to_string(),
        })?;
    Ok(bsn)
}

fn error_location(error: &ParseError) -> Option<Location> {
    let span = match error {
        ParseError::LexError(LexError::UnexpectedChar { line, column, .. }) => {
            return Some(Location {
                line: *line,
                column: *column,
            });
        }
        ParseError::UnexpectedToken(token) | ParseError::SpannedMessage { token, .. } => {
            &token.span
        }
        ParseError::EndOfInput | ParseError::Message(_) => return None,
    };
    Some(Location {
        line: span.line,
        column: span.column,
    })
}

fn end_of(text: &str) -> Location {
    let text = text.trim_end();
    let last_line = text.rsplit('\n').next().unwrap_or_default();
    Location {
        line: 1 + text.matches('\n').count() as u32,
        column: 1 + last_line.chars().count() as u32,
    }
}

/// Takes the entities out of the scene lists of `bsn`.
pub(crate) fn take_lists(bsn: &mut Commented<Bsn>) -> Vec<Vec<Commented<Bsn>>> {
    let lists = bsn.entries.iter_mut();
    lists
        .filter_map(|entry| match &mut entry.node {
            BsnEntry::RelatedSceneList { scene_list, .. } => Some(mem::take(&mut scene_list.0 .0)),
            _ => None,
        })
        .collect()
}

/// Spawns the entities of `bsn` without a place in a scene. [`move_scene_entity`] gives them one.
pub fn spawn_scene_entity(world: &mut World, mut bsn: Commented<Bsn>) -> Entity {
    let lists = take_lists(&mut bsn);
    let node = SceneNode(bsn);
    let name = Name::new(node.label());
    let entity = world.spawn((node, name)).id();
    for (list, scenes) in lists.into_iter().enumerate() {
        for scene in scenes {
            let child = spawn_scene_entity(world, scene);
            world
                .entity_mut(child)
                .insert((InSceneList(list), ChildOf(entity)));
        }
    }
    entity
}

/// The scene from `entity` on down, as it is written.
pub fn scene_bsn(world: &World, entity: Entity) -> Option<Commented<Bsn>> {
    let mut bsn = world.get::<SceneNode>(entity)?.0.clone();
    let lists = bsn
        .entries
        .iter_mut()
        .filter_map(|entry| match &mut entry.node {
            BsnEntry::RelatedSceneList { scene_list, .. } => Some(scene_list),
            _ => None,
        });
    for (list, scene_list) in lists.enumerate() {
        *scene_list = BsnSceneList(BsnSceneListItems(
            entities_in_list(world, entity, list)
                .into_iter()
                .filter_map(|child| scene_bsn(world, child))
                .collect(),
        ));
    }
    if world.get::<AssetDocument>(entity).is_some() {
        AssetDocument::unwrap(&mut bsn);
    }
    Some(bsn)
}

/// Prints the scene from `entity` on down. Returns `None` if it has no [`SceneNode`].
pub fn scene_text(world: &World, entity: Entity) -> Option<Result<String, PrintError>> {
    Some(BsnRoot(scene_bsn(world, entity)?).to_text())
}

/// The entities in a scene list of `parent`, see [`InSceneList`].
pub fn entities_in_list(world: &World, parent: Entity, list: usize) -> Vec<Entity> {
    let Some(children) = world.get::<Children>(parent) else {
        return Vec::new();
    };
    children
        .iter()
        .filter(|child| {
            world.get::<SceneNode>(*child).is_some()
                && world.get::<InSceneList>(*child) == Some(&InSceneList(list))
        })
        .collect()
}

/// `entity` and the entities below it in the order they are written, each before its own related
/// entities. The position in this list is the index in the [`SceneOrigin`](bevy_scene::SceneOrigin) of
/// what an app spawns from the text of the scene.
pub fn scene_entities(world: &World, entity: Entity) -> Vec<Entity> {
    let mut found = Vec::new();
    let mut waiting = Vec::from([entity]);
    while let Some(entity) = waiting.pop() {
        let Some(node) = world.get::<SceneNode>(entity) else {
            continue;
        };
        found.push(entity);
        let lists = 0..node.lists().count();
        let below = lists.flat_map(|list| entities_in_list(world, entity, list));
        let start = waiting.len();
        waiting.extend(below);
        waiting[start..].reverse();
    }
    found
}

/// The paths of the scenes that `entity` and the entities below it include, as they are written.
pub fn included_scenes(world: &World, entity: Entity) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = Vec::from([entity]);
    while let Some(entity) = waiting.pop() {
        if let Some(node) = world.get::<SceneNode>(entity) {
            found.extend(node.entries.iter().filter_map(|entry| match &entry.node {
                BsnEntry::CachedScene(BsnScene::Asset(path)) => Some(path.0.clone()),
                _ => None,
            }));
            waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        }
    }
    found
}

/// The root of the open scene that `entity` is part of, if it is part of one.
pub fn scene_root(world: &World, entity: Entity) -> Option<Entity> {
    let mut entity = entity;
    loop {
        world.get::<SceneNode>(entity)?;
        if world.get::<SceneDocument>(entity).is_some() {
            return Some(entity);
        }
        entity = world.get::<ChildOf>(entity)?.parent();
    }
}

/// Where `entity` is written, or `None` for the root of a scene and for an entity without a place.
pub fn scene_place(world: &World, entity: Entity) -> Option<ScenePlace> {
    let parent = world.get::<ChildOf>(entity)?.parent();
    let list = world.get::<InSceneList>(entity)?.0;
    let index = entities_in_list(world, parent, list)
        .iter()
        .position(|other| *other == entity)?;
    Some(ScenePlace {
        parent,
        list,
        index,
    })
}

/// Moves `entity`, with everything below it, to `place`. The index is the one it has afterwards, or
/// the end of the list if it is larger. An entity of an open scene stays in that scene.
pub fn move_scene_entity(
    world: &mut World,
    entity: Entity,
    place: ScenePlace,
) -> Result<(), PlaceError> {
    let ScenePlace {
        parent,
        list,
        index,
    } = place;
    if world.get::<SceneNode>(entity).is_none() {
        return Err(PlaceError::NotInScene(entity));
    }
    let node = world
        .get::<SceneNode>(parent)
        .ok_or(PlaceError::NotInScene(parent))?;
    if node.lists().nth(list).is_none() {
        return Err(PlaceError::MissingList(list));
    }
    let mut above = Some(parent);
    while let Some(ancestor) = above {
        if ancestor == entity {
            return Err(PlaceError::BelowItself);
        }
        above = world.get::<ChildOf>(ancestor).map(ChildOf::parent);
    }
    if let Some(root) = scene_root(world, entity)
        && scene_root(world, parent).is_some_and(|other| other != root)
    {
        return Err(PlaceError::OtherScene);
    }
    let mut siblings = entities_in_list(world, parent, list);
    siblings.retain(|sibling| *sibling != entity);
    let next = siblings.get(index).copied();
    world
        .entity_mut(entity)
        .remove::<ChildOf>()
        .insert(InSceneList(list));
    let position = next.and_then(|next| {
        let children = world.get::<Children>(parent)?;
        children.iter().position(|child| child == next)
    });
    let mut parent = world.entity_mut(parent);
    match position {
        Some(position) => parent.insert_child(position, entity),
        None => parent.add_child(entity),
    };
    Ok(())
}

/// Takes `entity`, with everything below it, out of its scene without despawning it, and returns where
/// it was. [`move_scene_entity`] puts it back.
pub fn detach_scene_entity(world: &mut World, entity: Entity) -> Option<ScenePlace> {
    let place = scene_place(world, entity)?;
    let root = scene_root(world, entity);
    world.entity_mut(entity).remove::<(ChildOf, InSceneList)>();
    if let Some(root) = root {
        note_detached(world, root, entity);
    }
    Some(place)
}

/// Takes `entity`, with everything below it, out of its scene like [`detach_scene_entity`]. The list it
/// was in is removed from its parent if it is empty afterwards and has no comments.
pub fn remove_scene_entity(world: &mut World, entity: Entity) -> Option<ScenePlace> {
    let place = detach_scene_entity(world, entity)?;
    remove_empty_list(world, place.parent, place.list);
    Some(place)
}

/// Removes a scene list without entities and comments. The lists after it move up by one.
pub fn remove_empty_list(world: &mut World, parent: Entity, list: usize) -> bool {
    let entry = world
        .get::<SceneNode>(parent)
        .and_then(|node| node.lists().nth(list).map(|(entry, _)| (node, entry)))
        .filter(|(node, entry)| node.entries[*entry].comments.is_empty())
        .map(|(_, entry)| entry);
    entry.is_some_and(|entry| remove_entry(world, parent, entry).is_some())
}

/// Places a copy of `entity`, with everything below it, behind it in its scene. If it has a name, the
/// copy gets a [`free_scene_name`]. Returns `None` for an entity without a place.
pub fn duplicate_scene_entity(world: &mut World, entity: Entity) -> Option<Entity> {
    duplicate_scene_entities(world, &[entity])?.pop()
}

/// Places copies of `entities`, which are in one list, behind the last of them like
/// [`duplicate_scene_entity`]. Returns `None` if they are not in one list.
pub fn duplicate_scene_entities(world: &mut World, entities: &[Entity]) -> Option<Vec<Entity>> {
    let last = *entities.last()?;
    let root = scene_root(world, last)?;
    let ScenePlace { parent, list, .. } = scene_place(world, last)?;
    let siblings = entities_in_list(world, parent, list);
    let in_list = siblings.iter().copied().collect::<EntityHashSet>();
    if !entities.iter().all(|entity| in_list.contains(entity)) {
        return None;
    }
    let mut names = UsedNames::of(world, root);
    let mut copies = Vec::with_capacity(entities.len());
    for entity in entities {
        let mut bsn = scene_bsn(world, *entity)?;
        for entry in &mut bsn.entries {
            if let BsnEntry::Name(name) = &mut entry.node {
                name.0 = names.free(&name.0);
            }
        }
        clear_locations(&mut bsn);
        let copy = spawn_scene_entity(world, bsn);
        world.entity_mut(copy).insert(InSceneList(list));
        copies.push(copy);
    }
    let children = world.get::<Children>(parent)?;
    let behind = 1 + children.iter().position(|child| child == last)?;
    world.entity_mut(parent).insert_children(behind, &copies);
    Some(copies)
}

/// The names of a scene.
struct UsedNames {
    names: HashSet<String>,
    /// The number that comes after the last one that was given out, for names without their number.
    next: HashMap<String, u32>,
}

impl UsedNames {
    fn of(world: &World, root: Entity) -> Self {
        let mut names = HashSet::default();
        let mut open = Vec::from([root]);
        while let Some(entity) = open.pop() {
            let name = world.get::<SceneNode>(entity).and_then(SceneNode::name);
            names.extend(name.map(ToString::to_string));
            open.extend(world.get::<Children>(entity).into_iter().flatten());
        }
        Self {
            names,
            next: HashMap::default(),
        }
    }

    /// Returns `name`, or else the name with the lowest free number. It is not free afterwards.
    fn free(&mut self, name: &str) -> String {
        if self.names.insert(name.to_string()) {
            return name.to_string();
        }
        let base = name.trim_end_matches(|digit: char| digit.is_ascii_digit());
        let next = self.next.entry(base.to_string()).or_insert(2);
        loop {
            let free = format!("{base}{next}");
            *next += 1;
            if self.names.insert(free.clone()) {
                return free;
            }
        }
    }
}

/// Places the entities of the scene in `text` at `place`. If the first one has a name, it gets a
/// [`free_scene_name`].
pub fn paste_scene_text(
    world: &mut World,
    text: &str,
    place: ScenePlace,
) -> Result<Entity, PasteError> {
    let root = scene_root(world, place.parent).ok_or(PlaceError::NotInScene(place.parent))?;
    let mut bsn = parse_scene(text)?;
    use_free_name(world, root, &mut bsn);
    clear_locations(&mut bsn);
    let entity = spawn_scene_entity(world, bsn);
    if let Err(error) = move_scene_entity(world, entity, place) {
        world.despawn(entity);
        return Err(error.into());
    }
    Ok(entity)
}

pub(crate) fn clear_locations(bsn: &mut Commented<Bsn>) {
    bsn.location = None;
    for entry in &mut bsn.entries {
        entry.location = None;
        if let BsnEntry::RelatedSceneList { scene_list, .. } = &mut entry.node {
            scene_list.0 .0.iter_mut().for_each(clear_locations);
        }
    }
}

fn use_free_name(world: &World, root: Entity, bsn: &mut Commented<Bsn>) {
    for entry in &mut bsn.entries {
        if let BsnEntry::Name(name) = &mut entry.node {
            name.0 = free_scene_name(world, root, &name.0);
        }
    }
}

/// Returns `name` if no entity of the scene has it, or else the name with the lowest free number.
pub fn free_scene_name(world: &World, root: Entity, name: &str) -> String {
    UsedNames::of(world, root).free(name)
}

/// Gives `entity` another name in its scene. Fails if the name is not an identifier or `entity` is not
/// part of a scene.
pub fn rename_scene_entity(
    world: &mut World,
    entity: Entity,
    name: &str,
) -> Result<(), RenameError> {
    let entry = BsnEntry::Name(name.into());
    let entries = Vec::from([entry.clone().into()]);
    BsnRoot(Bsn { entries }.into()).to_text()?;
    let mut node = world
        .get_mut::<SceneNode>(entity)
        .ok_or(RenameError::NotInScene(entity))?;
    let named = |entry: &Commented<BsnEntry>| matches!(entry.node, BsnEntry::Name(_));
    match node.entries.iter().rposition(named) {
        Some(index) => node.entries[index].node = entry,
        None => {
            let included =
                |entry: &Commented<BsnEntry>| matches!(entry.node, BsnEntry::CachedScene(_));
            let index = usize::from(node.entries.first().is_some_and(included));
            node.entries.insert(index, entry.into());
        }
    }
    Ok(())
}

/// Finds the first `Children` list of `entity`, or adds one after its other entries.
pub fn children_list(world: &mut World, entity: Entity) -> Option<usize> {
    let mut node = world.get_mut::<SceneNode>(entity)?;
    let is_children = |path: &Path| {
        path.segments
            .last()
            .is_some_and(|name| name.ident.0 == "Children")
    };
    if let Some(list) = node.lists().position(|(_, path)| is_children(path)) {
        return Some(list);
    }
    let list = node.lists().count();
    node.entries.push(
        BsnEntry::RelatedSceneList {
            relationship_target_path: ["Children"].into(),
            scene_list: BsnSceneList(BsnSceneListItems(Vec::new())),
        }
        .into(),
    );
    Some(list)
}

/// Removes an entry and returns it, or `None` if there is no such entry or it is a list with entities
/// in it.
pub fn remove_entry(
    world: &mut World,
    entity: Entity,
    index: usize,
) -> Option<Commented<BsnEntry>> {
    let node = world.get::<SceneNode>(entity)?;
    if index >= node.entries.len() {
        return None;
    }
    let list = node.lists().position(|(entry, _)| entry == index);
    if let Some(list) = list {
        if !entities_in_list(world, entity, list).is_empty() {
            return None;
        }
        shift_lists(world, entity, list + 1, |list| list - 1);
    }
    Some(world.get_mut::<SceneNode>(entity)?.entries.remove(index))
}

/// Inserts an entry in front of the entry at `index`, or at the end if there are fewer. The entities
/// in a scene list are spawned.
pub fn insert_entry(
    world: &mut World,
    entity: Entity,
    index: usize,
    mut entry: Commented<BsnEntry>,
) -> bool {
    let Some(node) = world.get::<SceneNode>(entity) else {
        return false;
    };
    let index = index.min(node.entries.len());
    if let BsnEntry::RelatedSceneList { scene_list, .. } = &mut entry.node {
        let scenes = mem::take(&mut scene_list.0 .0);
        let list = node.lists().filter(|(entry, _)| *entry < index).count();
        shift_lists(world, entity, list, |list| list + 1);
        for scene in scenes {
            let child = spawn_scene_entity(world, scene);
            world
                .entity_mut(child)
                .insert((InSceneList(list), ChildOf(entity)));
        }
    }
    let mut node = world
        .get_mut::<SceneNode>(entity)
        .expect("the entity was in the scene above");
    node.entries.insert(index, entry);
    true
}

fn shift_lists(world: &mut World, parent: Entity, from: usize, shift: impl Fn(usize) -> usize) {
    let children = world.get::<Children>(parent);
    let children = children.map(|children| children.to_vec());
    for child in children.unwrap_or_default() {
        if let Some(mut list) = world.get_mut::<InSceneList>(child)
            && list.0 >= from
        {
            list.0 = shift(list.0);
        }
    }
}
