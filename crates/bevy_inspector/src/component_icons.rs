//! The icons of components, which the entity tree and the details panel show.

use alloc::{borrow::Cow, vec::Vec};
use core::any::TypeId;

use bevy_app::App;
use bevy_ecs::{
    component::{Component, ComponentId},
    entity::Entity,
    reflect::AppTypeRegistry,
    resource::Resource,
    world::World,
};
use bevy_reflect::{TypePath, TypeRegistration};
use bevy_utils::DebugName;

use crate::{icons, stand_in::shown_as, InspectorComponents};

/// The icon of a component, see [`ComponentIcons`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentIcon {
    icon: Cow<'static, str>,
    priority: Option<i32>,
}

impl ComponentIcon {
    /// Shows the SVG document at the asset path `icon` in the header of the component.
    pub fn new(icon: impl Into<Cow<'static, str>>) -> Self {
        Self {
            icon: icon.into(),
            priority: None,
        }
    }

    /// Shows the icon also beside the entities that have the component. Of several such components
    /// the one with the highest `priority` counts, and the one registered last if they are equal.
    ///
    /// The icons that are built in have a negative priority.
    pub fn for_entities(mut self, priority: i32) -> Self {
        self.priority = Some(priority);
        self
    }
}

/// The icons of components, by type path. Add to it with [`ComponentIconsAppExt`].
#[derive(Resource, Debug, Default)]
pub struct ComponentIcons {
    entries: Vec<Entry>,
}

#[derive(Debug)]
struct Entry {
    type_path: Cow<'static, str>,
    type_id: Option<TypeId>,
    icon: ComponentIcon,
}

impl ComponentIcons {
    /// Sets the icon of the component with this type path, which the app does not need to have.
    pub fn register(&mut self, type_path: impl Into<Cow<'static, str>>, icon: ComponentIcon) {
        self.insert(Entry {
            type_path: type_path.into(),
            type_id: None,
            icon,
        });
    }

    fn insert(&mut self, entry: Entry) {
        self.entries.retain(|old| old.type_path != entry.type_path);
        let rank = entry.icon.priority;
        let index = self
            .entries
            .partition_point(|other| other.icon.priority > rank);
        self.entries.insert(index, entry);
    }

    /// The icon of the component with this type path.
    pub fn of_component(&self, type_path: &str) -> Option<&str> {
        let mut entries = self.entries.iter();
        let entry = entries.find(|entry| entry.type_path == type_path)?;
        Some(&entry.icon.icon)
    }

    /// The icon of an entity that has the components with these type paths, or [`icons::EMPTY`].
    pub fn of_components<'a>(&self, type_paths: impl IntoIterator<Item = &'a str>) -> &str {
        let type_paths: Vec<&str> = type_paths.into_iter().collect();
        self.entity_entries()
            .find(|entry| type_paths.contains(&&*entry.type_path))
            .map_or(icons::EMPTY, |entry| &entry.icon.icon)
    }

    fn entity_entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .take_while(|entry| entry.icon.priority.is_some())
    }
}

/// Adds to the [`ComponentIcons`] of an app.
pub trait ComponentIconsAppExt {
    /// Sets the icon of the component `C`.
    fn register_component_icon<C: Component + TypePath>(
        &mut self,
        icon: ComponentIcon,
    ) -> &mut Self;

    /// Sets the icon of the component with this type path, which the app does not need to have.
    fn register_component_icon_by_path(
        &mut self,
        type_path: impl Into<Cow<'static, str>>,
        icon: ComponentIcon,
    ) -> &mut Self;
}

impl ComponentIconsAppExt for App {
    fn register_component_icon<C: Component + TypePath>(
        &mut self,
        icon: ComponentIcon,
    ) -> &mut Self {
        let entry = Entry {
            type_path: C::type_path().into(),
            type_id: Some(TypeId::of::<C>()),
            icon,
        };
        self.world_mut()
            .get_resource_or_init::<ComponentIcons>()
            .insert(entry);
        self
    }

    fn register_component_icon_by_path(
        &mut self,
        type_path: impl Into<Cow<'static, str>>,
        icon: ComponentIcon,
    ) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<ComponentIcons>()
            .register(type_path, icon);
        self
    }
}

const CAMERA: i32 = -10;
const LIGHT: i32 = -20;
const VOLUME: i32 = -30;
const AUDIO: i32 = -40;
const MESH: i32 = -50;

/// The type paths of components that have an icon in every inspector, with that icon and the
/// priority it has for entities.
const BUILT_IN: &[(&str, &str, Option<i32>)] = &[
    ("bevy_camera::camera::Camera", icons::CAMERA, Some(CAMERA)),
    (
        "bevy_camera::components::Camera2d",
        icons::CAMERA,
        Some(CAMERA),
    ),
    (
        "bevy_camera::components::Camera3d",
        icons::CAMERA,
        Some(CAMERA),
    ),
    (
        "bevy_light::directional_light::DirectionalLight",
        icons::LIGHT,
        Some(LIGHT),
    ),
    (
        "bevy_light::point_light::PointLight",
        icons::LIGHT,
        Some(LIGHT),
    ),
    (
        "bevy_light::spot_light::SpotLight",
        icons::LIGHT,
        Some(LIGHT),
    ),
    (
        "bevy_light::rect_light::RectLight",
        icons::LIGHT,
        Some(LIGHT),
    ),
    (
        "bevy_light::ambient_light::AmbientLight",
        icons::LIGHT,
        Some(LIGHT),
    ),
    (
        "bevy_light::volumetric::FogVolume",
        icons::VOLUME,
        Some(VOLUME),
    ),
    ("bevy_light::probe::LightProbe", icons::VOLUME, Some(VOLUME)),
    (
        "bevy_light::probe::IrradianceVolume",
        icons::VOLUME,
        Some(VOLUME),
    ),
    (
        "bevy_audio::audio::AudioPlayer<bevy_audio::audio_source::AudioSource>",
        icons::AUDIO_SOURCE,
        Some(AUDIO),
    ),
    ("bevy_mesh::components::Mesh2d", icons::MESH, Some(MESH)),
    ("bevy_mesh::components::Mesh3d", icons::MESH, Some(MESH)),
    (
        "bevy_transform::components::transform::Transform",
        icons::ORIENTATION_LOCAL,
        None,
    ),
    (
        "bevy_transform::components::global_transform::GlobalTransform",
        icons::ORIENTATION_GLOBAL,
        None,
    ),
    ("bevy_camera::visibility::Visibility", icons::EYE, None),
    (
        "bevy_ecs::hierarchy::ChildOf",
        icons::RELATION_PARENT_CHILD,
        None,
    ),
    (
        "bevy_ecs::hierarchy::Children",
        icons::RELATION_PARENT_CHILD,
        None,
    ),
];

pub(crate) fn register_built_in_icons(app: &mut App) {
    for (type_path, icon, priority) in BUILT_IN {
        let registered = app
            .world_mut()
            .get_resource_or_init::<ComponentIcons>()
            .of_component(type_path)
            .is_some();
        if registered {
            continue;
        }
        let icon = ComponentIcon::new(*icon);
        let icon = match priority {
            Some(priority) => icon.for_entities(*priority),
            None => icon,
        };
        app.register_component_icon_by_path(*type_path, icon);
    }
}

/// The entries of [`ComponentIcons`] for entities, with the ids their components have in a world.
pub(crate) struct EntityIcons<'a> {
    entries: Vec<(&'a Entry, Option<ComponentId>)>,
}

impl<'a> EntityIcons<'a> {
    pub(crate) fn new(icons: Option<&'a ComponentIcons>, world: &World) -> Self {
        let registry = world
            .get_resource::<AppTypeRegistry>()
            .map(|registry| registry.read());
        let components = world.components();
        let id_of = |entry: &Entry| {
            let registered = || registry.as_ref()?.get_with_type_path(&entry.type_path);
            let type_id = entry
                .type_id
                .or_else(|| registered().map(TypeRegistration::type_id));
            match type_id {
                Some(type_id) => components.get_id(type_id),
                None if DebugName::ENABLED => components
                    .iter_registered()
                    .find(|(_, info)| *info.name() == *entry.type_path)
                    .map(|(id, _)| id),
                None => None,
            }
        };
        let entries = icons.into_iter().flat_map(ComponentIcons::entity_entries);
        Self {
            entries: entries.map(|entry| (entry, id_of(entry))).collect(),
        }
    }

    /// The icon of `entity`, by its components or its [`InspectorComponents`].
    pub(crate) fn of_entity(&self, world: &World, entity: Entity) -> &'a str {
        let own = world.get_entity(entity).ok();
        let described = own.and_then(|own| own.get::<InspectorComponents>());
        let shown = world.get_entity(shown_as(world, entity)).ok();
        #[cfg(feature = "remote")]
        let reported = own.and_then(|own| own.get::<crate::remote::RemoteComponents>());
        let has = |entry: &Entry, id: Option<ComponentId>| {
            if described.is_some_and(|described| described.contains(&entry.type_path)) {
                return true;
            }
            let Some(id) = id else {
                return false;
            };
            #[cfg(feature = "remote")]
            if let Some(reported) = reported {
                return reported.reported().any(|reported| reported == id);
            }
            shown.is_some_and(|shown| shown.contains_id(id))
        };
        self.entries
            .iter()
            .find(|(entry, id)| has(entry, *id))
            .map_or(icons::EMPTY, |(entry, _)| &entry.icon.icon)
    }
}

#[cfg(test)]
mod tests {
    use bevy_ecs::reflect::ReflectComponent;
    use bevy_reflect::Reflect;

    use super::*;
    use crate::InspectorStandIn;

    #[derive(Component, Reflect)]
    #[reflect(Component)]
    struct Door;

    #[derive(Component, TypePath)]
    struct Unregistered;

    const GAME_LAMP: &str = "game::Lamp";

    fn icon_of(app: &App, entity: Entity) -> &str {
        let world = app.world();
        let icons = world.get_resource::<ComponentIcons>();
        EntityIcons::new(icons, world).of_entity(world, entity)
    }

    #[test]
    fn the_icon_with_the_highest_priority_counts() {
        let mut icons = ComponentIcons::default();
        icons.register("a", ComponentIcon::new("a.svg").for_entities(1));
        icons.register("b", ComponentIcon::new("b.svg").for_entities(2));
        icons.register("c", ComponentIcon::new("c.svg").for_entities(2));
        icons.register("d", ComponentIcon::new("d.svg"));
        assert_eq!(icons.of_components(["a", "b"]), "b.svg");
        assert_eq!(icons.of_components(["a", "b", "c"]), "c.svg");
        assert_eq!(icons.of_components(["d"]), icons::EMPTY);
        assert_eq!(icons.of_component("d"), Some("d.svg"));

        icons.register("b", ComponentIcon::new("e.svg").for_entities(3));
        assert_eq!(icons.of_components(["a", "b", "c"]), "e.svg");
        assert_eq!(icons.of_component("b"), Some("e.svg"));
    }

    #[test]
    fn entities_get_the_icon_of_a_component_they_have() {
        let mut app = App::new();
        app.register_type::<Door>()
            .register_component_icon::<Unregistered>(ComponentIcon::new("own.svg").for_entities(0))
            .register_component_icon_by_path(
                Door::type_path(),
                ComponentIcon::new("door.svg").for_entities(-1),
            );
        let empty = app.world_mut().spawn_empty().id();
        let door = app.world_mut().spawn(Door).id();
        let both = app.world_mut().spawn((Door, Unregistered)).id();
        assert_eq!(icon_of(&app, empty), icons::EMPTY);
        assert_eq!(icon_of(&app, door), "door.svg");
        assert_eq!(icon_of(&app, both), "own.svg");
    }

    #[test]
    fn described_entities_get_the_icon_of_a_type_the_app_does_not_have() {
        let mut app = App::new();
        app.register_type::<Door>()
            .register_component_icon::<Door>(ComponentIcon::new("door.svg").for_entities(0))
            .register_component_icon_by_path(
                GAME_LAMP,
                ComponentIcon::new("lamp.svg").for_entities(1),
            );
        let world = app.world_mut();
        let described = world
            .spawn(InspectorComponents(alloc::vec![GAME_LAMP.into()]))
            .id();
        let shown = world.spawn(InspectorComponents::default()).id();
        world.spawn((Door, InspectorStandIn(shown)));
        assert_eq!(icon_of(&app, described), "lamp.svg");
        assert_eq!(icon_of(&app, shown), "door.svg");
    }

    #[test]
    fn an_icon_set_before_the_built_in_ones_stays() {
        let mut app = App::new();
        let camera = "bevy_camera::camera::Camera";
        app.register_component_icon_by_path(camera, ComponentIcon::new("own.svg"));
        register_built_in_icons(&mut app);
        let icons = app.world().resource::<ComponentIcons>();
        assert_eq!(icons.of_component(camera), Some("own.svg"));
        assert_eq!(
            icons.of_component(bevy_mesh::Mesh3d::type_path()),
            Some(icons::MESH)
        );
    }
}
