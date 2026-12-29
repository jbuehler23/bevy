//! Adding and removing components of the entities of a scene.

use alloc::{
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{
    component::ComponentInfo,
    name::Name,
    prelude::*,
    reflect::{AppTypeRegistry, ReflectComponent, ReflectFromTemplate, ReflectResource},
};
use bevy_feathers::{controls::FeathersButton, display::caption};
use bevy_inspector::{
    details_panel::{InspectorDetailsFooter, COMPONENT_CONTEXT_MENU},
    open_palette_with, InspectorSelection,
};
use bevy_operations::{
    menu::OperationContextMenuAppExt, palette::PaletteEntry, prelude::*, ui::RunOperation,
};
use bevy_reflect::{prelude::ReflectDefault, TypePath, TypeRegistration};
use bevy_remote::schemas::index::TypeSchema;
use bevy_scene::prelude::*;
use bevy_scene_document::{
    add_scene_component, has_scene_component, remove_scene_component, scene_parts, SceneComponent,
    SceneNode, ScenePart, SceneTypes,
};
use bevy_ui::{px, Display, Node, UiRect};

use super::{
    component_name,
    fields::component_of_key,
    operations::{edit, label_of, no_target, selected, target, with_target, ENTITY},
};
use crate::EditorMenuEntry;

pub(super) fn add_component_operations(app: &mut bevy_app::App) {
    app.register_operation::<AddComponent>()
        .register_operation::<RemoveComponent>()
        .add_observer(add_button)
        .add_context_menu_entry(
            COMPONENT_CONTEXT_MENU,
            EditorMenuEntry::operation::<RemoveComponent>(),
        );
}

/// Marker for the button below the components of an entity of a scene.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct AddComponentButton;

fn add_button(footer: On<Add<InspectorDetailsFooter>>, mut commands: Commands) {
    let button = bsn! {
        @FeathersButton {
            @caption: bsn! { @caption("Add Component...") },
        }
        AddComponentButton
        Node {
            display: Display::None,
            margin: UiRect::top(px(6)),
            flex_shrink: 0.0,
        }
        template(|_| Ok(RunOperation::new::<AddComponent>()))
    };
    commands
        .entity(footer.entity)
        .queue_spawn_related_scenes::<Children>(alloc::vec![button]);
}

/// Shows the button only for an entity of a scene.
pub(super) fn show_add_button(
    selection: Res<InspectorSelection>,
    nodes: Query<(), With<SceneNode>>,
    mut buttons: Query<&mut Node, With<AddComponentButton>>,
) {
    let selected = selected(&selection).is_some_and(|entity| nodes.contains(entity));
    let display = match selected {
        true => Display::Flex,
        false => Display::None,
    };
    for mut node in &mut buttons {
        if node.display != display {
            node.display = display;
        }
    }
}

/// A component that can be added.
#[derive(Debug, PartialEq)]
pub(super) struct Addable {
    pub type_path: String,
    pub name: String,
    pub requires: Vec<String>,
}

/// Lists the components that a scene can give to `entity` and that it does not have, first those of
/// the project. Once the types of the project are known, only components that it has are listed.
pub(super) fn addable_components(world: &mut World, entity: Entity) -> Vec<Addable> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let types = world.get_resource::<SceneTypes>().cloned();
    let types = types.filter(|types| !types.is_empty());
    let present = components_of(world, entity);

    let mut listed = BTreeMap::new();
    for registration in registry.iter() {
        let path = registration.type_info().type_path_table();
        let is_known = types
            .as_ref()
            .is_none_or(|types| types.get(path.path()).is_some());
        if !is_known
            || path.path().contains('<')
            || !is_addable(registration)
            || present.contains(&path.path().to_string())
        {
            continue;
        }
        let Some(requires) = requirements(world, registration) else {
            continue;
        };
        let key = (true, path.short_path().to_string(), path.path().to_string());
        listed.insert(key, requires);
    }
    for ty in types.iter().flat_map(SceneTypes::iter) {
        let path = ty.type_path();
        if registry.get_with_type_path(path).is_none()
            && !path.contains('<')
            && is_described_addable(&ty)
            && !present.contains(&path.to_string())
        {
            let requires = ty.component_info().into_iter();
            let requires = requires.flat_map(|info| &info.required_component_types);
            let requires = requires.map(|path| short_name(path)).collect();
            let key = (false, ty.short_path().to_string(), path.to_string());
            listed.insert(key, requires);
        }
    }
    listed
        .into_iter()
        .map(|((_, name, type_path), requires)| Addable {
            type_path,
            name,
            requires,
        })
        .collect()
}

/// The type paths of the components that the scene writes for `entity`.
fn components_of(world: &World, entity: Entity) -> Vec<String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let parts = scene_parts(world, entity).into_iter();
    parts
        .filter_map(|part| match part {
            ScenePart::Component(part) if !part.entries.is_empty() => {
                let registration = registry.get(part.component)?;
                Some(registration.type_info().type_path().to_string())
            }
            ScenePart::Described(part) if !part.entries.is_empty() => Some(part.type_path),
            _ => None,
        })
        .collect()
}

fn is_addable(registration: &TypeRegistration) -> bool {
    registration.contains::<ReflectComponent>()
        && !registration.contains::<ReflectResource>()
        && (registration.contains::<ReflectDefault>()
            || registration.contains::<ReflectFromTemplate>())
        && registration.type_info().type_path() != Name::type_path()
}

fn is_described_addable(ty: &TypeSchema) -> bool {
    let reflects = |name| ty.reflect_types().iter().any(|own| own == name);
    let is_relationship = ty
        .component_info()
        .is_some_and(|info| info.relationship_kind.is_some());
    reflects("Component") && !reflects("Resource") && !is_relationship
}

/// The names of the components that come with one, or `None` if it is a relationship, which a scene
/// writes in another way.
fn requirements(world: &mut World, registration: &TypeRegistration) -> Option<Vec<String>> {
    let component = registration.data::<ReflectComponent>()?;
    let id = component.register_component(world);
    let components = world.components();
    let info = components.get_info(id)?;
    if info.relationship_accessor().is_some() {
        return None;
    }
    let required = info.required_components().iter_ids();
    let names = required
        .filter_map(|id| components.get_info(id))
        .map(ComponentInfo::name);
    Some(names.map(|name| short_name(&name.to_string())).collect())
}

fn short_name(path: &str) -> String {
    let path = path.split('<').next().unwrap_or(path);
    path.rsplit("::").next().unwrap_or(path).to_string()
}

impl Addable {
    fn entry(self, entity: Entity) -> PaletteEntry {
        let module = self.type_path.rsplit_once("::");
        let module = module.map_or("", |(module, _)| module);
        let description = match self.requires.is_empty() {
            true => module.to_string(),
            false => format!("{module}, requires {}", self.requires.join(", ")),
        };
        let args = OperationArgs::new()
            .with("entity", entity)
            .with("component", self.type_path);
        PaletteEntry::of::<AddComponent>(self.name)
            .with_args(args)
            .with_description(description)
    }
}

/// Adds a component with its default value to an entity of the scene. Without the argument
/// `component` it opens a list to choose one from.
pub struct AddComponent;

impl Operation for AddComponent {
    const ID: &'static str = "scene.component.add";
    const LABEL: &'static str = "Add Component...";
    const DESCRIPTION: &'static str = "Adds a component to the selected entity";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>("component", "The type path of the component").optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let Some(key) = args.get::<String>("component") else {
                let components = addable_components(world, entity).into_iter();
                let entries = components.map(|component| component.entry(entity));
                let entries = entries.collect();
                open_palette_with(world, "Search components...", entries);
                return OperationOutcome::Finished;
            };
            let name = component_name(world, key);
            let label = format!("Add {name} to {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                let component = component_of_key(world, key)?;
                match add_scene_component(world, entity, &component) {
                    Ok(true) => Ok(Some(entity)),
                    Ok(false) => Err("the entity already has it".to_string()),
                    Err(error) => Err(error.to_string()),
                }
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(with_target())
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(no_target())
    }
}

/// Removes a component from an entity of the scene.
pub struct RemoveComponent;

impl Operation for RemoveComponent {
    const ID: &'static str = "scene.component.remove";
    const LABEL: &'static str = "Remove Component";
    const DESCRIPTION: &'static str = "Removes the component from the entity";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>("component", "The type path of the component"),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some((entity, component)) = removable(world, args) else {
                return OperationOutcome::Canceled;
            };
            let name = args.get::<String>("component");
            let name = component_name(world, name.map_or("", String::as_str));
            let label = format!("Remove {name} from {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                remove_scene_component(world, entity, &component)
                    .map_err(|error| error.to_string())?;
                Ok(Some(entity))
            })
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| removable(world, args).is_some(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The entity has no entry of its own for this component".to_string())
        }))
    }
}

/// The entity and component in the arguments, if the scene has an entry for the component.
fn removable(world: &World, args: &OperationArgs) -> Option<(Entity, SceneComponent)> {
    let entity = target(world, args)?;
    let component = component_of_key(world, args.get::<String>("component")?).ok()?;
    has_scene_component(world, entity, &component).then_some((entity, component))
}
