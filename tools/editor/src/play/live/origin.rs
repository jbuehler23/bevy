//! Finds the entity of an open scene that an entity of the game was spawned from, and the reverse.
//!
//! The game records the file, a hash of its text and the number of the entity in it. The editor keeps the
//! same for the scenes that were open when the game started. Names are not looked at.

use bevy::{
    editor::scene_document::{
        scene_bsn, scene_entities, scene_parts, scene_root, spawn_scene_text, InSceneList,
        SceneDocument, SceneNode, ScenePart,
    },
    prelude::*,
    scene::{hash_scene_text, SceneOrigin},
};

use crate::scene::active_scene;

/// The scenes that were open when the game started, with the texts that it reads.
#[derive(Default)]
pub struct PlayedScenes {
    scenes: Vec<PlayedScene>,
    /// The paths of the scenes with changes that were not saved.
    unsaved: Vec<String>,
}

struct PlayedScene {
    path: String,
    text: u64,
    root: Entity,
    /// The entities in the order they are written.
    entities: Vec<Entity>,
}

impl PlayedScenes {
    /// Adds the open scene at `root`, which the game reads as `text` from `path`.
    pub fn add(&mut self, world: &World, root: Entity, path: &str, text: &[u8]) {
        let mut read = World::new();
        let same = str::from_utf8(text)
            .ok()
            .and_then(|text| spawn_scene_text(&mut read, text).ok())
            .is_some_and(|read_root| scene_bsn(&read, read_root) == scene_bsn(world, root));
        if same {
            self.scenes.push(PlayedScene {
                path: path.to_owned(),
                text: hash_scene_text(text),
                root,
                entities: scene_entities(world, root),
            });
        }
    }

    pub fn add_unsaved(&mut self, path: &str) {
        self.unsaved.push(path.to_owned());
    }

    /// Whether a scene other than the one at `root` had changes that were not saved.
    pub fn has_unsaved_besides(&self, root: Entity) -> bool {
        let own = self.scenes.iter().find(|scene| scene.root == root);
        self.unsaved
            .iter()
            .any(|path| own.is_none_or(|own| own.path != *path))
    }

    /// Forgets the scene at `root` when another text takes its place.
    pub fn forget(&mut self, root: Entity) {
        self.scenes.retain(|scene| scene.root != root);
    }

    /// The entity of the open scene in the active tab that `entity` of the game was spawned from, or why
    /// there is no certain one.
    pub fn scene_entity(
        &self,
        world: &World,
        game: &World,
        entity: Entity,
    ) -> Result<Entity, String> {
        let origin = game.get::<SceneOrigin>(entity).ok_or(
            "The game does not say that this entity is from a scene file. It made the entity itself, or \
            its Bevy version does not record it",
        )?;
        let found = self.written_as(world, origin)?;
        if with_origin(game, origin).nth(1).is_some() {
            return Err(format!(
                "The game has this entity of {} more than once",
                origin.scene
            ));
        }
        if scene_root(world, found) != active_scene(world) {
            return Err(format!(
                "This entity is part of {}. Open its tab first",
                origin.scene
            ));
        }
        Ok(found)
    }

    /// The entity of the game that was spawned from `entity` of an open scene, if there is one and no other.
    pub fn game_entity(&self, world: &World, game: &World, entity: Entity) -> Option<Entity> {
        let root = scene_root(world, entity)?;
        let scene = self.scenes.iter().find(|scene| scene.root == root)?;
        let index = scene.entities.iter().position(|other| *other == entity)?;
        let origin = SceneOrigin {
            scene: scene.path.clone(),
            text: scene.text,
            index: index.try_into().ok()?,
        };
        let mut found = with_origin(game, &origin);
        found.next().filter(|_| found.next().is_none())
    }

    fn written_as(&self, world: &World, origin: &SceneOrigin) -> Result<Entity, String> {
        let path = &origin.scene;
        let scene = self.scenes.iter().find(|scene| scene.path == *path);
        let scene = scene.ok_or_else(|| {
            format!("This entity is from {path}, which was not open as the game reads it when the game started")
        })?;
        if scene.text != origin.text {
            return Err(format!(
                "The game has read another text of {path} than the one the editor had when the game started"
            ));
        }
        if world.get::<SceneDocument>(scene.root).is_none() {
            return Err(format!("{path} was closed after the game started"));
        }
        let entity = usize::try_from(origin.index).ok();
        let entity = entity.and_then(|index| scene.entities.get(index)).copied();
        entity
            .filter(|entity| scene_root(world, *entity) == Some(scene.root))
            .ok_or_else(|| format!("This entity is no longer in {path}"))
    }

    /// Whether `entity` of the game is below the same parent as `found` in its scene.
    pub fn has_same_parent(
        &self,
        world: &World,
        game: &World,
        entity: Entity,
        found: Entity,
    ) -> bool {
        let parent = game.get::<ChildOf>(entity).map(ChildOf::parent);
        let origin = parent.and_then(|parent| game.get::<SceneOrigin>(parent));
        let place = world
            .get::<InSceneList>(found)
            .zip(world.get::<ChildOf>(found));
        let Some((list, written_parent)) = place else {
            let own = game.get::<SceneOrigin>(entity);
            return origin.is_none_or(|parent| own.is_none_or(|own| own.scene != parent.scene));
        };
        let written_parent = written_parent.parent();
        let lists = world.get::<SceneNode>(written_parent);
        let list = lists.and_then(|node| Some(node.lists().nth(list.0)?.1.to_type_path()));
        if list.is_none_or(|list| list.rsplit("::").next() != Some("Children")) {
            return parent.is_none();
        }
        let Some(found_parent) = origin.and_then(|origin| self.written_as(world, origin).ok())
        else {
            return false;
        };
        found_parent == written_parent
            || self.scenes.iter().any(|scene| {
                scene.root == written_parent && includes(world, found_parent, &scene.path)
            })
    }
}

fn includes(world: &World, entity: Entity, path: &str) -> bool {
    let parts = scene_parts(world, entity);
    parts
        .iter()
        .any(|part| matches!(part, ScenePart::Include { path: included, .. } if included == path))
}

fn with_origin<'a>(game: &'a World, origin: &'a SceneOrigin) -> impl Iterator<Item = Entity> + 'a {
    game.iter_entities()
        .filter(move |entity| entity.get::<SceneOrigin>() == Some(origin))
        .map(|entity| entity.id())
}
