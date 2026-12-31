use crate::{
    edit::{included_part, is_entry_of, sources_in},
    preview::include_of,
    resolve::{component_parts, include_path, Include},
    FieldSource, SceneComponent, SceneNode, ScenePart,
};
use alloc::string::String;
use bevy_ecs::{entity::Entity, world::World};
use bevy_reflect::PartialReflect;

/// What an entity of a scene was written with at one time, with the included scene as it was then.
///
/// Values are read with the types that the app has when they are asked for.
#[derive(Clone)]
pub struct EntitySnapshot {
    node: SceneNode,
    include: Option<Include>,
}

impl EntitySnapshot {
    /// Keeps what `entity` is written with now, or returns `None` if it is not part of a scene.
    pub fn new(world: &World, entity: Entity) -> Option<Self> {
        let node = world.get::<SceneNode>(entity)?;
        Some(Self {
            node: node.clone(),
            include: include_of(world, entity, node),
        })
    }

    /// Takes over the included scene of `other`, if it is one with the same path.
    pub fn take_include(&mut self, other: &Self) {
        if include_path(&self.node) == include_path(&other.node) {
            self.include.clone_from(&other.include);
        }
    }

    /// The component that its entries or the included scene gave the entity. `None` if there was none or
    /// if its entries have a mistake.
    pub fn component(&self, world: &World, component: &SceneComponent) -> Option<ScenePart> {
        let include = self.include.as_ref();
        let mut entries = self.node.entries.iter();
        if !entries.any(|entry| is_entry_of(world, &entry.node, component)) {
            return included_part(world, &self.node, include, component);
        }
        let parts = component_parts(world, &self.node, include);
        let part = match component {
            SceneComponent::Own(component) => {
                let mut own = parts.own.into_iter();
                ScenePart::Component(own.find(|part| part.component == *component)?)
            }
            SceneComponent::Described(type_path) => {
                let mut described = parts.described.into_iter();
                ScenePart::Described(described.find(|part| part.type_path == *type_path)?)
            }
        };
        let entries = match &part {
            ScenePart::Component(part) => &part.entries,
            ScenePart::Described(part) => &part.entries,
            _ => return None,
        };
        let mut problems = parts.problems.iter();
        (!problems.any(|problem| entries.contains(&problem.entry))).then_some(part)
    }

    /// Where the field at `path` of a component came from. See [`field_sources`](crate::field_sources).
    pub fn field_source(
        &self,
        world: &World,
        component: &SceneComponent,
        value: &dyn PartialReflect,
        path: &str,
    ) -> FieldSource {
        let paths = [String::from(path)];
        let include = self.include.as_ref();
        sources_in(world, &self.node, include, component, value, &paths)[0]
    }

    /// The [`hash_scene_text`](bevy_scene::hash_scene_text) of the included scene, of the one that it
    /// includes, and so on. It is empty if the entity includes none, and has a `None` for a text that is not
    /// known.
    pub fn included_texts(&self) -> &[Option<u64>] {
        match &self.include {
            Some(include) if include.scene.is_some() => &include.texts,
            Some(_) => &[None],
            None if include_path(&self.node).is_some() => &[None],
            None => &[],
        }
    }
}
