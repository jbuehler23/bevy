//! Adding and removing components of the entities of a scene.

use alloc::{
    boxed::Box,
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_annotations::ReadOnly;
use bevy_app::Propagate;
use bevy_asset::AssetServer;
use bevy_bsn::types::Path as BsnPath;
use bevy_ecs::{
    component::ComponentInfo,
    name::Name,
    prelude::*,
    reflect::{AppTypeRegistry, ReflectComponent, ReflectFromTemplate, ReflectResource},
};
use bevy_feathers::{
    constants::{fonts, size},
    controls::FeathersButton,
    display::{caption, icon},
    font_styles::InheritableFont,
    theme::{SurfaceLevel, ThemeContext, ThemedText},
};
use bevy_inspector::{
    details_panel::{InspectorDetailsToolbar, COMPONENT_CONTEXT_MENU},
    icons, open_palette_with, InspectorSelection, PaletteChoices,
};
use bevy_operations::{
    menu::OperationContextMenuAppExt, palette::PaletteEntry, prelude::*, ui::RunOperation,
};
use bevy_picking::Pickable;
use bevy_reflect::{
    prelude::ReflectDefault, PartialReflect, ReflectPath, ReflectRef, TypeInfo, TypePath,
    TypeRegistration,
};
use bevy_remote::schemas::{
    docs::type_description,
    dynamic::{asset_value_json, clone_dynamic, OpaqueJson, ASSET_VALUE},
    index::TypeSchema,
    reflect_json::{change_dynamic, JsonReader},
};
use bevy_scene::prelude::*;
use bevy_scene_document::{
    add_scene_component, has_scene_component, remove_scene_component, replace_scene_field,
    scene_parts, AssetValue, SceneComponent, SceneNode, ScenePart, SceneTypes,
};
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{px, AlignItems, Display, Node, UiRect};
use bevy_utils::prelude::ShortName;
use serde_json::{Map, Value};

use super::{
    component_name,
    fields::component_of_key,
    operations::{
        change_each, changed_entities, edit, label_of, label_of_all, no_target, selected, target,
        whole_selection, with_target, ENTITY, WITH_SELECTION, WITH_SELECTION_PARAM,
    },
    placed::details::placed_scene_buttons,
};
use crate::{cancel_with, is_unattended, EditorMenuEntry, EditorSceneAppExt};

pub(super) fn add_component_operations(app: &mut bevy_app::App) {
    app.register_operation::<AddComponent>()
        .register_operation::<RemoveComponent>()
        .register_operation::<SetComponent>()
        .add_scene_edit_operation::<AddComponent>()
        .add_scene_edit_operation::<RemoveComponent>()
        .add_scene_edit_operation::<SetComponent>()
        .add_observer(add_button)
        .add_context_menu_entry(
            COMPONENT_CONTEXT_MENU,
            EditorMenuEntry::operation::<RemoveComponent>().with_args(whole_selection()),
        );
}

/// Marker for the button above the components of an entity of a scene.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct AddComponentButton;

fn add_button(toolbar: On<Add<InspectorDetailsToolbar>>, mut commands: Commands) {
    let button = bsn! {
        @FeathersButton {
            @caption: bsn! {
                Node {
                    align_items: AlignItems::Center,
                    column_gap: px(6),
                }
                Pickable::IGNORE
                ThemedText
                Children [
                    @icon(icons::DETAILS_PANEL)
                    --
                    @caption("Add Component")
                ]
            },
        }
        AddComponentButton
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::SMALL_FONT,
            weight: FontWeight::MEDIUM,
        }
        Node {
            display: Display::None,
            height: px(26),
            margin: UiRect::bottom(px(6)),
            flex_shrink: 0.0,
        }
        Propagate::<ThemeContext>(ThemeContext(SurfaceLevel::Base))
        template(|_| Ok(RunOperation::new::<AddComponent>().with_args(whole_selection())))
    };
    let rows: [Box<dyn Scene>; 2] = [Box::new(placed_scene_buttons()), Box::new(button)];
    let rows = Vec::from(rows);
    commands
        .entity(toolbar.entity)
        .queue_spawn_related_scenes::<Children>(rows);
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
pub(crate) struct Addable {
    pub type_path: String,
    pub name: String,
    pub requires: Vec<String>,
    /// What the component is for.
    pub description: Option<String>,
}

/// Lists the components that a scene can give to `entities` and that not all of them have, first those
/// of the project. Once the types of the project are known, only components that it has are listed.
pub(crate) fn addable_components(world: &mut World, entities: &[Entity]) -> Vec<Addable> {
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let types = world.get_resource::<SceneTypes>().cloned();
    let types = types.filter(|types| !types.is_empty());
    let mut present = entities.iter().map(|entity| components_of(world, *entity));
    let first = present.next().unwrap_or_default();
    let present = present.fold(first, |mut present, other| {
        present.retain(|component| other.contains(component));
        present
    });

    let mut listed = BTreeMap::new();
    for registration in registry.iter() {
        let path = registration.type_info().type_path_table();
        let is_known = types
            .as_ref()
            .is_none_or(|types| types.get(path.path()).is_some());
        if !is_known
            || !can_be_written(path.path())
            || !is_addable(registration)
            || present.contains(&path.path().to_string())
        {
            continue;
        }
        let Some(requires) = requirements(world, registration) else {
            continue;
        };
        let key = (true, path.short_path().to_string(), path.path().to_string());
        let description = types
            .as_ref()
            .and_then(|types| {
                types
                    .get(path.path())?
                    .description()
                    .map(ToString::to_string)
            })
            .or_else(|| type_description(registration.type_info()));
        listed.insert(key, (requires, description));
    }
    for ty in types.iter().flat_map(SceneTypes::iter) {
        let path = ty.type_path();
        if registry.get_with_type_path(path).is_none()
            && can_be_written(path)
            && is_described_addable(&ty)
            && !present.contains(&path.to_string())
        {
            let requires = ty.component_info().into_iter();
            let requires = requires.flat_map(|info| &info.required_component_types);
            let requires = requires.map(|path| short_name(path)).collect();
            let key = (false, ty.short_path().to_string(), path.to_string());
            let description = ty.description().map(ToString::to_string);
            listed.insert(key, (requires, description));
        }
    }
    listed
        .into_iter()
        .map(|((_, name, type_path), (requires, description))| Addable {
            type_path,
            name,
            requires,
            description,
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
        && !is_read_only(registration.type_info())
}

fn is_read_only(ty: &TypeInfo) -> bool {
    let attributes = match ty {
        TypeInfo::Struct(info) => info.custom_attributes(),
        TypeInfo::TupleStruct(info) => info.custom_attributes(),
        TypeInfo::Enum(info) => info.custom_attributes(),
        _ => return false,
    };
    attributes.contains::<ReadOnly>()
}

fn is_described_addable(ty: &TypeSchema) -> bool {
    let reflects = |name| ty.reflect_types().iter().any(|own| own == name);
    let is_relationship = ty
        .component_info()
        .is_some_and(|info| info.relationship_kind.is_some());
    let is_read_only = ty.annotations().is_some_and(|own| own.read_only);
    reflects("Component") && !reflects("Resource") && !is_relationship && !is_read_only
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

/// Whether a scene can name the type. It cannot if the type has a parameter such as an array.
fn can_be_written(type_path: &str) -> bool {
    type_path.parse::<BsnPath>().is_ok()
}

fn short_name(path: &str) -> String {
    ShortName(path).to_string()
}

impl Addable {
    fn entry(self, args: OperationArgs) -> PaletteEntry {
        let own_path = self.type_path.split('<').next();
        let module = own_path.and_then(|path| path.rsplit_once("::"));
        let module = module.map_or("", |(module, _)| module);
        let description = match self.requires.is_empty() {
            true => module.to_string(),
            false => format!("{module}, requires {}", self.requires.join(", ")),
        };
        let args = args.with("component", self.type_path);
        let entry = PaletteEntry::of::<AddComponent>(self.name)
            .with_args(args)
            .with_description(description);
        match self.description {
            Some(description) => entry.with_tooltip(description),
            None => entry,
        }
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
        WITH_SELECTION_PARAM,
        OperationParam::new::<String>("component", "The type path or the name of the component")
            .optional(),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let entities = changed_entities(world, args);
            let Some(entity) = entities.last().copied() else {
                return OperationOutcome::Canceled;
            };
            let Some(key) = args.get::<String>("component") else {
                if is_unattended(world) {
                    return cancel_with(world, "The parameter `component` is missing");
                }
                let mut args = OperationArgs::new().with("entity", entity);
                if entities.len() > 1 {
                    args = args.with(WITH_SELECTION, true);
                }
                let components = addable_components(world, &entities).into_iter();
                let entries = components.map(|component| component.entry(args.clone()));
                let entries = entries.collect();
                open_palette_with(world, PaletteChoices::new("Search components...", entries));
                return OperationOutcome::Finished;
            };
            let name = component_name(world, key);
            let label = format!("Add {name} to {}", label_of_all(world, &entities));
            edit(world, entity, label, |world| {
                let component = component_of_key(world, key)?;
                let entities = entities.into_iter().map(|entity| (entity, ()));
                change_each(
                    world,
                    entities,
                    |world, entity, ()| match add_scene_component(world, entity, &component) {
                        Ok(true) => Ok(()),
                        Ok(false) => Err("the entity already has it".to_string()),
                        Err(error) => Err(error.to_string()),
                    },
                )?;
                Ok(Some(entity))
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
        WITH_SELECTION_PARAM,
        OperationParam::new::<String>("component", "The type path or the name of the component"),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let (Some(entity), Some((entities, component))) =
                (changed_entities(world, args).pop(), removable(world, args))
            else {
                return OperationOutcome::Canceled;
            };
            let name = args.get::<String>("component");
            let name = component_name(world, name.map_or("", String::as_str));
            let label = format!("Remove {name} from {}", label_of_all(world, &entities));
            edit(world, entity, label, |world| {
                let entities = entities.into_iter().map(|entity| (entity, ()));
                change_each(world, entities, |world, entity, ()| {
                    let removed = remove_scene_component(world, entity, &component);
                    removed.map(|_| ()).map_err(|error| error.to_string())
                })?;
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

/// The component in the arguments, and the entities to change for which the scene has an entry for it.
fn removable(world: &World, args: &OperationArgs) -> Option<(Vec<Entity>, SceneComponent)> {
    let component = component_of_key(world, args.get::<String>("component")?).ok()?;
    let mut entities = changed_entities(world, args);
    entities.retain(|entity| has_scene_component(world, *entity, &component));
    (!entities.is_empty()).then_some((entities, component))
}

/// Changes a component of an entity of the scene, and adds it before if the entity does not have it.
///
/// The value is JSON with only the fields to change, see [`bevy_remote::schemas::reflect_json`].
pub struct SetComponent;

impl Operation for SetComponent {
    const ID: &'static str = "scene.component.set";
    const LABEL: &'static str = "Set Component";
    const DESCRIPTION: &'static str = "Changes the values of a component of an entity";
    const PARAMETERS: &'static [OperationParam] = &[
        ENTITY,
        OperationParam::new::<String>("component", "The type path or the name of the component"),
        OperationParam::new::<OpaqueJson>(
            "value",
            "An object with the fields to change, or the whole value of a component without fields",
        ),
    ];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(entity) = target(world, args) else {
                return OperationOutcome::Canceled;
            };
            let key = args.required::<String>("component");
            let OpaqueJson(Some(value)) = args.required::<OpaqueJson>("value") else {
                return cancel_with(world, "The parameter `value` is missing");
            };
            let name = component_name(world, key);
            let label = format!("Set {name} of {}", label_of(world, entity));
            edit(world, entity, label, |world| {
                let component = component_of_key(world, key)?;
                write_json(world, entity, &component, value)?;
                Ok(Some(entity))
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

fn write_json(
    world: &mut World,
    entity: Entity,
    component: &SceneComponent,
    json: &Value,
) -> Result<(), String> {
    if value_of(world, entity, component).is_none() {
        add_scene_component(world, entity, component).map_err(|error| error.to_string())?;
    }
    let value = value_of(world, entity, component).ok_or("the component has no value")?;
    let registry = world.resource::<AppTypeRegistry>().clone();
    let types = world.get_resource::<SceneTypes>().cloned();
    let assets = world.get_resource::<AssetServer>().cloned();
    let registry = registry.read();
    let reader = JsonReader::new(&registry).with_assets(assets.as_ref());
    let mut fields = Vec::new();
    split_fields(&*value, json, &mut Vec::new(), &mut fields);

    for (path, json) in fields {
        let value = value_of(world, entity, component).ok_or("the component has no value")?;
        let changed = match component {
            SceneComponent::Own(_) => reader.changed(&*value, &json),
            SceneComponent::Described(type_path) => {
                let ty = types.as_ref().and_then(|types| types.get(type_path));
                change_dynamic(&*value, &json, ty.ok_or("the type is not known")?)
            }
        };
        let changed = changed.map_err(|error| error.to_string())?;
        let field = match path.as_str() {
            "" => &*changed,
            path => path
                .reflect_element(&*changed)
                .map_err(|error| error.to_string())?,
        };
        replace_scene_field(world, entity, component, &path, field)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn value_of(
    world: &World,
    entity: Entity,
    component: &SceneComponent,
) -> Option<Box<dyn PartialReflect>> {
    scene_parts(world, entity)
        .iter()
        .find_map(|part| match (part, component) {
            (ScenePart::Component(part), SceneComponent::Own(id)) if part.component == *id => {
                Some(clone_dynamic(part.value().as_partial_reflect()))
            }
            (ScenePart::Described(part), SceneComponent::Described(path))
                if part.type_path == *path =>
            {
                Some(clone_dynamic(part.value()))
            }
            _ => None,
        })
}

/// A part of a path, and the names of the objects that the JSON for it is in.
type Step = (String, Vec<String>);

/// Splits `json` into one change for each field that is not a struct itself, with its path. Each has the JSON for the whole
/// component.
fn split_fields(
    value: &dyn PartialReflect,
    json: &Value,
    path: &mut Vec<Step>,
    changes: &mut Vec<(String, Value)>,
) {
    if let ReflectRef::TupleStruct(tuple) = value.reflect_ref()
        && tuple.field_len() == 1
        && let Some(field) = tuple.field(0)
        && let Some((name, json)) = asset_value_json(json)
    {
        let is_same = |asset: &AssetValue| {
            let type_path = asset.value_type_path();
            type_path == name || ShortName(type_path).to_string() == name
        };
        match value.try_downcast_ref::<AssetValue>() {
            Some(asset) if is_same(asset) => {
                path.push(("0".into(), Vec::from([ASSET_VALUE.into(), name.into()])));
                split_fields(field, json, path, changes);
                path.pop();
                return;
            }
            None if field.try_downcast_ref::<AssetValue>().is_some_and(is_same) => {
                path.push(("0".into(), Vec::new()));
                split_fields(
                    field,
                    &in_objects(&[ASSET_VALUE.into(), name.into()], json.clone()),
                    path,
                    changes,
                );
                path.pop();
                return;
            }
            _ => {}
        }
    }
    if let ReflectRef::Struct(fields) = value.reflect_ref() {
        let given: Option<Vec<(String, &Value)>> = match json {
            Value::Object(given) if !given.is_empty() => {
                let given = given.iter();
                Some(given.map(|(name, json)| (name.clone(), json)).collect())
            }
            Value::Array(items)
                if items.len() == fields.field_len() && items.iter().all(Value::is_number) =>
            {
                let names = fields.iter_fields().map(|(name, _)| name.to_string());
                Some(names.zip(items).collect())
            }
            _ => None,
        };
        let is_known = |name: &String| fields.field(name).is_some();
        if let Some(given) = given
            && given.iter().all(|(name, _)| is_known(name))
        {
            for (name, json) in given {
                if let Some(field) = fields.field(&name) {
                    path.push((name.clone(), Vec::from([name])));
                    split_fields(field, json, path, changes);
                    path.pop();
                }
            }
            return;
        }
    }
    let whole = path.iter().rev();
    let whole = whole.fold(json.clone(), |json, (_, names)| in_objects(names, json));
    let path = path.iter().map(|(part, _)| part.as_str());
    changes.push((path.collect::<Vec<_>>().join("."), whole));
}

fn in_objects(names: &[String], json: Value) -> Value {
    let names = names.iter().rev();
    names.fold(json, |json, name| {
        Value::Object(Map::from_iter([(name.clone(), json)]))
    })
}
