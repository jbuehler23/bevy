//! Compares the components of an entity of the game with those of its entity in the scene.

use bevy::{
    ecs::{entity::Entity, reflect::AppTypeRegistry, world::World},
    editor::scene_document::{
        edit_scene, field_sources, included_component, replace_described_field, scene_parts,
        set_scene_field, unwritable_field_reason, EditSceneError, FieldSource, SceneComponent,
        SceneEdit, SceneNode, ScenePart, SceneProblems,
    },
    inspector::remote::{
        change_remote_component, read_remote_value, RemoteComponent, RemoteType, RemoteValues,
    },
    prelude::*,
    reflect::{PartialReflect, ReflectPath, ReflectRef, TypeInfo, TypeRegistry},
    utils::prelude::ShortName,
};
use bevy_remote::schemas::{
    dynamic::{clone_dynamic, replace_dynamic, OpaqueJson},
    index::{SchemaRegistry, TypeSchema},
    reflect_json::value_to_json,
};
use serde_json::Value;

const TEXT_LENGTH: usize = 60;
const NOT_SENT: &str = "The game does not send it";
const IS_REFERENCE: &str = "A reference to an entity is not the same one in the scene";
const IS_ASSET: &str = "The game does not send the path of an asset";

/// A field with another value in the game than in the scene.
pub struct Difference {
    /// The path of the field in the component, or an empty text for the whole component.
    pub path: String,
    pub scene: Box<dyn PartialReflect>,
    pub game: Box<dyn PartialReflect>,
    /// Both values as text.
    pub text: [String; 2],
}

/// A component of the game next to the one in the scene.
#[derive(Default)]
pub struct Compared {
    pub differences: Vec<Difference>,
    /// The paths of the fields that cannot be compared or written, and why.
    pub left_out: Vec<(String, String)>,
}

impl Compared {
    /// The fields as lines of text.
    pub fn describe(&self) -> String {
        let differences = self.differences.iter().map(|difference| {
            let [scene, game] = &difference.text;
            let path = shown_path(&difference.path);
            format!("{path}: {scene} in the scene, {game} in the game")
        });
        let left_out = self.left_out.iter();
        let left_out =
            left_out.map(|(path, reason)| format!("{} is left out: {reason}", shown_path(path)));
        differences.chain(left_out).collect::<Vec<_>>().join("\n")
    }
}

fn shown_path(path: &str) -> &str {
    match path {
        "" | "0" => "Value",
        _ => path,
    }
}

/// Compares `component` of the game with the one that `entity` has in its scene. `has_other_scenes` tells
/// that the game reads scenes that the values from an included scene can differ by.
pub fn compare(
    world: &World,
    entity: Entity,
    component: &RemoteComponent,
    types: Option<&SchemaRegistry>,
    has_other_scenes: bool,
) -> Result<Compared, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut parts = scene_parts(world, entity);
    let key = key_of(&registry, &component.type_path);
    let is_same = |id| key == SceneComponent::Own(id);
    let has_own = parts.iter().any(|part| match part {
        ScenePart::Component(part) => is_same(part.component),
        ScenePart::Described(part) => part.type_path == component.type_path,
        _ => false,
    });
    if !has_own {
        parts.extend(included_component(world, entity, &key));
    }
    let found = parts.iter().find_map(|part| match part {
        ScenePart::Component(part) if is_same(part.component) => {
            Some((part.value().as_partial_reflect(), &part.entries))
        }
        ScenePart::Described(part) if part.type_path == component.type_path => {
            Some((part.value(), &part.entries))
        }
        _ => None,
    });
    let (scene, entries) = found.ok_or("The scene does not have this component")?;
    let problems = world.get::<SceneProblems>(entity);
    if problems.is_some_and(|problems| {
        let mut problems = problems.0.iter();
        problems.any(|problem| entries.contains(&problem.entry))
    }) {
        return Err("The component has a mistake in the scene".to_owned());
    }
    let json = component.value.as_ref();
    let json = json.ok_or("The game does not send the value of this component")?;
    let read = read_remote_value(&component.type_path, json, &registry, types);
    let (game, ty) = read.ok_or("The editor does not know the type of this component")?;
    let described = match (&key, ty) {
        (SceneComponent::Own(_), RemoteType::Own(_)) => None,
        (SceneComponent::Described(_), RemoteType::Described(ty)) => Some(ty),
        _ => return Err("The type of the component has changed since the game started".to_owned()),
    };
    let has_include = parts
        .iter()
        .any(|part| matches!(part, ScenePart::Include { .. }));
    let mut comparison = Comparison {
        world,
        registry: &registry,
        entity,
        component: key,
        whole: scene,
        is_include_uncertain: has_include && has_other_scenes,
        compared: Compared::default(),
    };
    comparison.compare(scene, &*game, Some(json), described, String::new());
    Ok(comparison.compared)
}

fn key_of(registry: &TypeRegistry, type_path: &str) -> SceneComponent {
    let own = registry.get_with_type_path(type_path);
    own.map(|own| SceneComponent::Own(own.type_id()))
        .unwrap_or_else(|| SceneComponent::Described(type_path.to_owned()))
}

struct Comparison<'a> {
    world: &'a World,
    registry: &'a TypeRegistry,
    entity: Entity,
    component: SceneComponent,
    /// The value of the component in the scene.
    whole: &'a dyn PartialReflect,
    is_include_uncertain: bool,
    compared: Compared,
}

impl Comparison<'_> {
    /// `json` is what the game sent for `game`, or `None` if all of it is known to be there.
    fn compare(
        &mut self,
        scene: &dyn PartialReflect,
        game: &dyn PartialReflect,
        json: Option<&Value>,
        ty: Option<TypeSchema<'_>>,
        path: String,
    ) {
        match (scene.reflect_ref(), game.reflect_ref(), json) {
            (ReflectRef::Struct(scene), ReflectRef::Struct(game), json)
                if json.is_none_or(|json| json.is_object() || is_numbers(json)) =>
            {
                let fields = json.and_then(Value::as_object);
                for (name, scene) in scene.iter_fields() {
                    let path = match path.is_empty() {
                        true => name.to_owned(),
                        false => format!("{path}.{name}"),
                    };
                    let json = fields.map(|fields| fields.get(name));
                    match (game.field(name), json) {
                        (Some(game), None | Some(Some(_))) => {
                            let ty = ty.and_then(|ty| {
                                let mut fields = ty.fields();
                                fields.find(|field| field.name == name)?.ty
                            });
                            self.compare(scene, game, json.flatten(), ty, path);
                        }
                        _ => self.leave_out(path, NOT_SENT),
                    }
                }
            }
            (ReflectRef::TupleStruct(scene), ReflectRef::TupleStruct(game), json)
                if scene.field_len() == game.field_len()
                    && json.is_none_or(|json| {
                        scene.field_len() == 1
                            || json.as_array().map(Vec::len) == Some(scene.field_len())
                    }) =>
            {
                for (index, scene) in scene.iter_fields().enumerate() {
                    let path = match path.is_empty() {
                        true => index.to_string(),
                        false => format!("{path}.{index}"),
                    };
                    let json = json.map(|json| match json.as_array() {
                        Some(items) if game.field_len() > 1 => &items[index],
                        _ => json,
                    });
                    let ty = ty.and_then(|ty| ty.fields().nth(index)?.ty);
                    if let Some(game) = game.field(index) {
                        self.compare(scene, game, json, ty, path);
                    }
                }
            }
            _ => {
                if let Err(reason) = self.compare_whole(scene, game, json, ty, &path) {
                    self.leave_out(path, reason);
                }
            }
        }
    }

    fn leave_out(&mut self, path: String, reason: impl Into<String>) {
        self.compared.left_out.push((path, reason.into()));
    }

    fn compare_whole(
        &mut self,
        scene: &dyn PartialReflect,
        game: &dyn PartialReflect,
        json: Option<&Value>,
        ty: Option<TypeSchema<'_>>,
        path: &str,
    ) -> Result<(), String> {
        if has_unknown(scene) {
            return Err("The value in the scene is not known".to_owned());
        }
        if has_unknown(game) || json.is_some_and(|json| !is_complete(game, json)) {
            return Err(reference_reason(game, ty, 0).unwrap_or(NOT_SENT).to_owned());
        }
        let is_own = matches!(self.component, SceneComponent::Own(_));
        let type_of = |value: &dyn PartialReflect| {
            let info = value.get_represented_type_info()?;
            Some(info.type_path())
        };
        if is_own && type_of(scene) != type_of(game) {
            return Err("It is written in another form in a scene".to_owned());
        }
        let json = [scene, game].map(|value| value_to_json(value, self.registry));
        if scene.reflect_partial_eq(game) == Some(true) || json[0] == json[1] {
            return Ok(());
        }
        if let Some(reason) = reference_reason(game, ty, 0) {
            return Err(reason.to_owned());
        }
        let new = replaced(self.whole, path, game).ok_or("Its value cannot be copied")?;
        let reason = unwritable_field_reason(self.world, &self.component, &*new, path);
        if let Some(reason) = reason {
            return Err(reason);
        }
        let sources = field_sources(
            self.world,
            self.entity,
            &self.component,
            self.whole,
            &[path.to_owned()],
        );
        match sources.map(|sources| sources.into_iter().next()) {
            Ok(Some(FieldSource::Written)) => {}
            Ok(Some(FieldSource::Unknown)) | Ok(None) => {
                return Err("The scene that it comes from is not loaded".to_owned());
            }
            Ok(Some(_)) if self.is_include_uncertain => {
                return Err(
                    "It can come from a scene that was not saved when the game started".to_owned(),
                );
            }
            Ok(Some(_)) => {}
            Err(error) => return Err(error.to_string()),
        }
        self.compared.differences.push(Difference {
            path: path.to_owned(),
            scene: clone_dynamic(scene),
            game: clone_dynamic(game),
            text: json.map(|json| shortened(json.to_string())),
        });
        Ok(())
    }
}

fn is_numbers(json: &Value) -> bool {
    let items = json.as_array();
    items.is_some_and(|items| {
        items
            .iter()
            .all(|item| item.is_number() || is_numbers(item))
    })
}

fn shortened(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(TEXT_LENGTH) {
        text.truncate(end);
        text.push_str("...");
    }
    text
}

/// The parts of a value.
fn parts_of(value: &dyn PartialReflect) -> Vec<&dyn PartialReflect> {
    match value.reflect_ref() {
        ReflectRef::Struct(value) => value.iter_fields().map(|(_, field)| field).collect(),
        ReflectRef::TupleStruct(value) => value.iter_fields().collect(),
        ReflectRef::Tuple(value) => value.iter_fields().collect(),
        ReflectRef::List(value) => value.iter().collect(),
        ReflectRef::Array(value) => value.iter().collect(),
        ReflectRef::Enum(value) => value.iter_fields().map(|field| field.value()).collect(),
        ReflectRef::Map(value) => value.iter().flat_map(|(key, value)| [key, value]).collect(),
        ReflectRef::Set(value) => value.iter().collect(),
        _ => Vec::new(),
    }
}

/// Why a value that is or can have a reference to an entity or an asset is left out.
fn reference_reason(
    value: &dyn PartialReflect,
    ty: Option<TypeSchema<'_>>,
    depth: usize,
) -> Option<&'static str> {
    let type_path = value.get_represented_type_info().map(TypeInfo::type_path);
    if type_path.is_some_and(|path| path.starts_with("bevy_asset::handle::Handle<")) {
        return Some(IS_ASSET);
    }
    if value.try_downcast_ref::<Entity>().is_some() {
        return Some(IS_REFERENCE);
    }
    let of_type = ty.and_then(|ty| type_reason(ty, depth));
    of_type.or_else(|| {
        let mut parts = parts_of(value).into_iter();
        parts.find_map(|part| reference_reason(part, None, depth))
    })
}

fn type_reason(ty: TypeSchema<'_>, depth: usize) -> Option<&'static str> {
    if ty.is_asset_handle() {
        return Some(IS_ASSET);
    }
    if ty.type_path() == Entity::type_path() {
        return Some(IS_REFERENCE);
    }
    if depth > 8 {
        return None;
    }
    let fields = ty.fields().filter_map(|field| field.ty);
    let variants = ty.variants().flat_map(|variant| {
        let fields = variant.fields().filter_map(|field| field.ty);
        fields.collect::<Vec<_>>()
    });
    let pair = ty.key_value().map(<[_; 2]>::from);
    let mut inside = fields
        .chain(variants)
        .chain(ty.items())
        .chain(pair.into_iter().flatten());
    inside.find_map(|ty| type_reason(ty, depth + 1))
}

/// Whether a part of the value is not known.
fn has_unknown(value: &dyn PartialReflect) -> bool {
    match value.try_downcast_ref::<OpaqueJson>() {
        Some(json) => json.0.is_none(),
        None => parts_of(value).into_iter().any(has_unknown),
    }
}

/// Whether `json` has all the parts of `value`. An app leaves out fields that are not serialized, and they
/// are read as their defaults.
fn is_complete(value: &dyn PartialReflect, json: &Value) -> bool {
    let are_items = |parts: Vec<&dyn PartialReflect>, json: &Value| {
        json.as_array().is_some_and(|items| {
            items.len() == parts.len()
                && parts
                    .iter()
                    .zip(items)
                    .all(|(part, json)| is_complete(*part, json))
        })
    };
    match value.reflect_ref() {
        ReflectRef::Struct(value) => match json {
            Value::Object(fields) => value.iter_fields().all(|(name, field)| {
                let json = fields.get(name);
                json.is_some_and(|json| is_complete(field, json))
            }),
            _ => is_numbers(json) || value.field_len() == 0,
        },
        ReflectRef::TupleStruct(fields) if fields.field_len() == 1 => {
            fields.iter_fields().all(|field| is_complete(field, json))
        }
        ReflectRef::Enum(fields) => {
            let parts = parts_of(value);
            let name = fields.variant_name();
            let is_named = fields.name_at(0).is_some();
            let held = json.as_object().and_then(|json| json.get(name));
            match (&*parts, held) {
                ([], _) => true,
                (_, Some(Value::Object(held))) if is_named => fields.iter_fields().all(|field| {
                    let json = field.name().and_then(|name| held.get(name));
                    json.is_some_and(|json| is_complete(field.value(), json))
                }),
                ([part], Some(held)) => is_complete(*part, held),
                ([part], None) if name == "Some" => is_complete(*part, json),
                (_, Some(held)) => are_items(parts, held),
                _ => false,
            }
        }
        ReflectRef::TupleStruct(_)
        | ReflectRef::Tuple(_)
        | ReflectRef::List(_)
        | ReflectRef::Array(_) => are_items(parts_of(value), json),
        _ => true,
    }
}

/// A copy of `value` with `new` at `path`.
fn replaced(
    value: &dyn PartialReflect,
    path: &str,
    new: &dyn PartialReflect,
) -> Option<Box<dyn PartialReflect>> {
    let mut copy = clone_dynamic(value);
    if copy.try_as_reflect().is_some() {
        put(&mut *copy, path, new).then_some(copy)
    } else {
        let path = bevy::reflect::ParsedPath::parse(path).ok()?;
        let accesses = path.0.iter().map(|access| access.access.clone());
        Some(replace_dynamic(value, &accesses.collect::<Vec<_>>(), new))
    }
}

/// Puts `new` at `path` of a value that has a type of its own.
fn put(value: &mut dyn PartialReflect, path: &str, new: &dyn PartialReflect) -> bool {
    let field = path.reflect_element_mut(value).ok();
    let field = field.and_then(PartialReflect::try_as_reflect_mut);
    let new = new.reflect_clone().ok();
    field
        .zip(new)
        .is_some_and(|(field, new)| field.set(new).is_ok())
}

/// Writes the values of the game into the scene as one step of its history.
pub fn write_to_scene(
    world: &mut World,
    entity: Entity,
    type_path: &str,
    name: &str,
    differences: &[Difference],
) -> Result<(), String> {
    let component = key_of(&world.resource::<AppTypeRegistry>().read(), type_path);
    let label = world.get::<SceneNode>(entity).map(SceneNode::label);
    let label = format!("Write {name} of {}", label.unwrap_or_default());
    edit_scene(world, entity, SceneEdit::new(label), |world| {
        for Difference { path, game, .. } in differences {
            let mut is_put = true;
            let written = match &component {
                SceneComponent::Own(_) => {
                    set_scene_field(world, entity, &component, path, |value| {
                        is_put = put(value, path, &**game);
                    })
                }
                SceneComponent::Described(type_path) => {
                    replace_described_field(world, entity, type_path, path, |value| {
                        replaced(value, path, &**game).unwrap_or_else(|| {
                            is_put = false;
                            clone_dynamic(value)
                        })
                    })
                }
            };
            written.map_err(|error: EditSceneError| error.to_string())?;
            if !is_put {
                return Err(format!("`{path}` cannot be written"));
            }
        }
        Ok(())
    })
}

/// Sends the values of the scene to the game.
pub fn send_to_game(
    world: &mut World,
    type_path: &str,
    differences: &[Difference],
) -> Result<(), String> {
    let mut problem = None;
    change_remote_component(world, type_path, |value, _| {
        let mut paths = Vec::new();
        for Difference { path, scene, .. } in differences {
            match replaced(&**value, path, &**scene) {
                Some(new) => {
                    *value = new;
                    paths.push(path.clone());
                }
                None => problem = Some(format!("`{path}` cannot be sent")),
            }
        }
        paths
    })?;
    problem.map_or(Ok(()), Err)
}

/// The component of the selected entity of the game that `key` names, by its type path or its short name.
pub fn component_of_key<'a>(values: &'a RemoteValues, key: &str) -> Option<&'a RemoteComponent> {
    values.get(key).or_else(|| {
        let mut named = values
            .components()
            .iter()
            .filter(|component| ShortName(&component.type_path).to_string() == key);
        named.next().filter(|_| named.next().is_none())
    })
}
