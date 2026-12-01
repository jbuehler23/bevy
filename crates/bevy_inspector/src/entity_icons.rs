//! The icons the entity tree shows before each entity's name.
//!
//! [`EntityIcons`] maps components to icons. An app gives its own component an icon with
//! [`EntityIconAppExt`], the same call the inspector uses for its built-in icons.

use alloc::{string::String, vec::Vec};

use bevy_app::App;
use bevy_camera::Camera;
use bevy_ecs::{
    component::{Component, ComponentId},
    entity::Entity,
    reflect::AppTypeRegistry,
    resource::Resource,
    world::World,
};
use bevy_reflect::{GetTypeRegistration, TypePath};

use crate::icons;

/// A component that gives an entity its entity tree icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityIcon {
    /// The type path of the component, as registered in the [`AppTypeRegistry`].
    pub type_path: String,
    /// The asset path of the icon.
    pub icon: String,
    /// Wins over the entries with a lower priority when an entity has both components.
    pub priority: i32,
}

/// The icons the entity tree shows before each entity's name, chosen from its components.
///
/// An entity shows the icon of the entry with the highest priority among its components, or the
/// [`fallback`](Self::fallback) icon. Entries with the same priority rank in registration order.
/// Components are matched by type path through the [`AppTypeRegistry`], so a component only
/// matches once it is registered for reflection.
///
/// [`InspectorPlugin`](crate::InspectorPlugin) registers cameras with priority 40, lights with
/// 30, meshes with 20 and audio sources with 10. Remote entities only match the components the
/// remote source mirrors, which are the label-defining ones.
#[derive(Resource, Clone, Debug)]
pub struct EntityIcons {
    entries: Vec<EntityIcon>,
    fallback: Option<String>,
}

impl Default for EntityIcons {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            fallback: Some(icons::EMPTY_ENTITY.into()),
        }
    }
}

impl EntityIcons {
    /// Gives entities with the component at `type_path` the `icon`. Registering a type path again
    /// replaces its icon and priority.
    pub fn register(
        &mut self,
        type_path: impl Into<String>,
        icon: impl Into<String>,
        priority: i32,
    ) -> &mut Self {
        let entry = EntityIcon {
            type_path: type_path.into(),
            icon: icon.into(),
            priority,
        };
        match self
            .entries
            .iter_mut()
            .find(|existing| existing.type_path == entry.type_path)
        {
            Some(existing) => *existing = entry,
            None => self.entries.push(entry),
        }
        self
    }

    /// Removes the entry of the component at `type_path`.
    pub fn unregister(&mut self, type_path: &str) -> &mut Self {
        self.entries.retain(|entry| entry.type_path != type_path);
        self
    }

    /// The icon of entities that match no entry.
    pub fn fallback(&self) -> Option<&str> {
        self.fallback.as_deref()
    }

    /// Sets the icon of entities that match no entry. With `None` they show no icon.
    pub fn set_fallback(&mut self, icon: Option<String>) -> &mut Self {
        self.fallback = icon;
        self
    }

    /// The entries in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &EntityIcon> {
        self.entries.iter()
    }

    /// The entries whose component is known to `world`, by priority.
    pub(crate) fn resolve(
        &self,
        world: &World,
        registry: Option<&AppTypeRegistry>,
    ) -> ResolvedEntityIcons<'_> {
        let mut by_priority: Vec<(i32, ComponentId, &str)> = registry
            .map(|registry| {
                let registry = registry.read();
                self.entries
                    .iter()
                    .filter_map(|entry| {
                        let type_id = registry.get_with_type_path(&entry.type_path)?.type_id();
                        let id = world.components().get_id(type_id)?;
                        Some((entry.priority, id, entry.icon.as_str()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        by_priority.sort_by_key(|(priority, ..)| core::cmp::Reverse(*priority));
        ResolvedEntityIcons {
            by_priority: by_priority
                .into_iter()
                .map(|(_, id, icon)| (id, icon))
                .collect(),
            fallback: self.fallback(),
        }
    }
}

/// The entries of [`EntityIcons`] matched to the component ids of one world.
#[derive(Default)]
pub(crate) struct ResolvedEntityIcons<'a> {
    by_priority: Vec<(ComponentId, &'a str)>,
    fallback: Option<&'a str>,
}

impl<'a> ResolvedEntityIcons<'a> {
    /// The icon of `entity` in the world these were resolved for.
    pub(crate) fn icon(&self, world: &World, entity: Entity) -> Option<&'a str> {
        let entity = world.get_entity(entity).ok()?;
        #[cfg(feature = "remote")]
        if let Some(record) = entity.get::<crate::remote::RemoteComponents>() {
            return self
                .by_priority
                .iter()
                .find(|(id, _)| record.reported().any(|reported| reported == *id))
                .map(|(_, icon)| *icon)
                .or(self.fallback);
        }
        self.by_priority
            .iter()
            .find(|(id, _)| entity.contains_id(*id))
            .map(|(_, icon)| *icon)
            .or(self.fallback)
    }
}

/// Gives components entity tree icons in [`EntityIcons`].
pub trait EntityIconAppExt {
    /// Gives entities with the component `C` the `icon`, and registers `C` for reflection.
    fn register_entity_icon<C: Component + GetTypeRegistration + TypePath>(
        &mut self,
        icon: impl Into<String>,
        priority: i32,
    ) -> &mut Self;

    /// Gives entities with the component at `type_path` the `icon`. The component matches once it
    /// is registered for reflection.
    fn register_entity_icon_by_type_path(
        &mut self,
        type_path: impl Into<String>,
        icon: impl Into<String>,
        priority: i32,
    ) -> &mut Self;
}

impl EntityIconAppExt for App {
    fn register_entity_icon<C: Component + GetTypeRegistration + TypePath>(
        &mut self,
        icon: impl Into<String>,
        priority: i32,
    ) -> &mut Self {
        self.register_type::<C>()
            .register_entity_icon_by_type_path(C::type_path(), icon, priority)
    }

    fn register_entity_icon_by_type_path(
        &mut self,
        type_path: impl Into<String>,
        icon: impl Into<String>,
        priority: i32,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<EntityIcons>()
            .register(type_path, icon, priority);
        self
    }
}

pub(crate) const LIGHT_TYPES: [&str; 4] = [
    "bevy_light::directional_light::DirectionalLight",
    "bevy_light::point_light::PointLight",
    "bevy_light::spot_light::SpotLight",
    "bevy_light::rect_light::RectLight",
];

pub(crate) const MESH_TYPES: [&str; 2] = [
    "bevy_mesh::components::Mesh2d",
    "bevy_mesh::components::Mesh3d",
];

pub(crate) const AUDIO_SOURCE_TYPE: &str = "bevy_audio::audio::PlaybackSettings";

pub(crate) fn register_builtin_entity_icons(app: &mut App) {
    app.register_entity_icon::<Camera>(icons::CAMERA_ENTITY, 40);
    for light in LIGHT_TYPES {
        app.register_entity_icon_by_type_path(light, icons::LIGHT_ENTITY, 30);
    }
    for mesh in MESH_TYPES {
        app.register_entity_icon_by_type_path(mesh, icons::MESH_ENTITY, 20);
    }
    app.register_entity_icon_by_type_path(AUDIO_SOURCE_TYPE, icons::AUDIO_SOURCE_ENTITY, 10);
}
