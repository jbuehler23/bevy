//! Compares the components of an entity of the game with those of its entity in the scene.

use bevy::{
    ecs::{entity::Entity, reflect::AppTypeRegistry, world::World},
    editor::scene_document::{
        component_with_path, edit_scene, field_sources, included_component,
        replace_described_field, scene_parts, set_scene_field, unwritable_field_reason,
        EditSceneError, FieldSource, SceneComponent, SceneEdit, SceneNode, ScenePart,
        SceneProblems, SceneTypes,
    },
    inspector::remote::{
        change_remote_component, read_remote_value, RemoteComponent, RemoteType, RemoteValues,
    },
    prelude::*,
    reflect::{PartialReflect, ReflectPath, ReflectRef, TypeInfo, TypeRegistry},
    utils::prelude::ShortName,
};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{clone_dynamic, replace_dynamic},
    index::{SchemaRegistry, TypeSchema},
    reflect_json::value_to_json,
};
use serde_json::Value;

use super::{
    origin::PlayedEntity,
    same::is_same,
    sent::{doubt, has_asset_value, has_unknown, is_numbers, parts_of, Doubt, SentType},
};

const TEXT_LENGTH: usize = 60;
const NOT_SENT: &str = "The game does not send it";
const NOT_DESCRIBED: &str = "The project does not describe it";
const NOT_FINITE: &str = "It is not a finite number in the game";
const UNCLEAR: &str = "The game sends no value, which can mean more than one thing";
const HIDDEN: &str = "The game does not send all of its fields";
const IS_REFERENCE: &str = "A reference to an entity is not the same one in the scene";
const IS_ASSET: &str = "The game does not send the path of an asset";
const IS_ASSET_VALUE: &str =
    "The asset is written in the scene, and the game does not send the values of an asset";
const IS_SAME_ELSE: &str = "The fields that can be compared are the same in the scene";
const IS_SAME: &str = "The game has the same values as the scene";

/// What was changed since the game started, for a field that has another value in the game than in the
/// scene.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// The value in the game. It can be written into the scene.
    Game,
    /// The value in the scene. The game still has the one it was started with.
    Scene,
    /// Both, to different values.
    Both,
    /// The value in the game cannot be written, for this reason.
    Unwritable(String),
}

impl Change {
    /// The kind in a few words.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Game => "Differs",
            Self::Both => "Both changed",
            Self::Scene => "Scene changed",
            Self::Unwritable(_) => "Not writable",
        }
    }

    /// Why the field is not written into the scene.
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Game => None,
            Self::Scene => Some("Only the scene was changed since the game started"),
            Self::Both => Some("The scene was changed too since the game started"),
            Self::Unwritable(reason) => Some(reason),
        }
    }
}

/// A field with another value in the game than in the scene.
pub struct Difference {
    /// The path of the field in the component, or an empty text for the whole component.
    pub path: String,
    pub scene: Box<dyn PartialReflect>,
    pub game: Box<dyn PartialReflect>,
    /// Both values as text.
    pub text: [String; 2],
    pub change: Change,
}

/// A component of the game next to the one in the scene.
#[derive(Default)]
pub struct Compared {
    pub differences: Vec<Difference>,
    /// The paths of the fields that cannot be compared, and why.
    pub left_out: Vec<(String, String)>,
}

impl Compared {
    /// The differences that can be written into the scene.
    pub fn writable(&self) -> impl Iterator<Item = &Difference> {
        let differences = self.differences.iter();
        differences.filter(|difference| difference.change == Change::Game)
    }

    /// Why nothing can be written into the scene.
    pub fn write_problem(&self) -> Option<String> {
        let is_none = self.writable().next().is_none();
        is_none.then(|| self.describe())
    }

    /// Why the game cannot get values of the scene.
    pub fn revert_problem(&self) -> Option<String> {
        self.differences.is_empty().then(|| self.describe())
    }

    /// What the differences have in common in a few words, or `None` if there are none.
    pub fn label(&self) -> Option<&'static str> {
        let first = self.differences.first()?.change.label();
        let mut others = self.differences.iter();
        Some(if others.all(|other| other.change.label() == first) {
            first
        } else if self.writable().next().is_some() {
            "Partly writable"
        } else {
            "Not writable"
        })
    }

    /// The paths of the fields with differences.
    pub fn paths(&self) -> Vec<String> {
        let differences = self.differences.iter();
        differences
            .map(|difference| difference.path.clone())
            .collect()
    }

    /// The fields as lines of text.
    pub fn describe(&self) -> String {
        if self.differences.is_empty() && self.left_out.is_empty() {
            return IS_SAME.to_owned();
        }
        let differences = self.differences.iter().map(|difference| {
            let [scene, game] = &difference.text;
            let path = shown_path(&difference.path);
            let line = format!("{path}: {scene} in the scene, {game} in the game");
            match difference.change.reason() {
                Some(reason) => format!("{line}. It is not written: {reason}"),
                None => line,
            }
        });
        let left_out = self.left_out.iter();
        let left_out =
            left_out.map(|(path, reason)| format!("{} is left out: {reason}", shown_path(path)));
        let is_same = self.differences.is_empty().then(|| IS_SAME_ELSE.to_owned());
        let lines = is_same.into_iter().chain(differences).chain(left_out);
        lines.collect::<Vec<_>>().join("\n")
    }
}

fn shown_path(path: &str) -> &str {
    match path {
        "" | "0" => "Value",
        _ => path,
    }
}

fn value_of(part: &ScenePart) -> Option<&dyn PartialReflect> {
    match part {
        ScenePart::Component(part) => Some(part.value().as_partial_reflect()),
        ScenePart::Described(part) => Some(part.value()),
        _ => None,
    }
}

/// Compares `component` of the game with the one that `entity` has in its scene now, and with the one it
/// had when the game started.
pub fn compare(
    world: &World,
    entity: Entity,
    component: &RemoteComponent,
    types: Option<&SchemaRegistry>,
    played: &PlayedEntity<'_>,
) -> Result<Compared, String> {
    let registry = world.resource::<AppTypeRegistry>().read();
    let mut parts = scene_parts(world, entity);
    let key = key_of(world, &registry, &component.type_path);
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
        ScenePart::Component(own) if is_same(own.component) => {
            Some((value_of(part)?, &own.entries))
        }
        ScenePart::Described(described) if described.type_path == component.type_path => {
            Some((value_of(part)?, &described.entries))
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
    let json = json.ok_or_else(|| match has_asset_value(scene) {
        true => IS_ASSET_VALUE,
        false => "The game does not send the value of this component",
    })?;
    let read = read_remote_value(&component.type_path, json, &registry, types);
    let (game, ty) = read.ok_or("The editor cannot read the value that the game sends")?;
    let described = match (&key, ty) {
        (SceneComponent::Own(_), RemoteType::Own(_)) => None,
        (SceneComponent::Described(_), RemoteType::Described(ty)) => Some(ty),
        _ => return Err("The type of the component has changed since the game started".to_owned()),
    };
    let start = played.snapshot.component(world, &key);
    let mut comparison = Comparison {
        world,
        registry: &registry,
        entity,
        type_path: &component.type_path,
        component: key,
        whole: scene,
        played,
        start: start.as_ref().and_then(value_of),
        compared: Compared::default(),
    };
    comparison.compare(scene, &*game, Some(json), described, String::new());
    Ok(comparison.compared)
}

fn key_of(world: &World, registry: &TypeRegistry, type_path: &str) -> SceneComponent {
    component_with_path(registry, world.get_resource::<SceneTypes>(), type_path)
        .unwrap_or_else(|| SceneComponent::Described(type_path.to_owned()))
}

struct Comparison<'a> {
    world: &'a World,
    registry: &'a TypeRegistry,
    entity: Entity,
    type_path: &'a str,
    component: SceneComponent,
    /// The value of the component in the scene.
    whole: &'a dyn PartialReflect,
    played: &'a PlayedEntity<'a>,
    /// The value that the scene had when the game started.
    start: Option<&'a dyn PartialReflect>,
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
        if scene.try_downcast_ref::<AssetValue>().is_some() {
            return self.leave_out(path, IS_ASSET_VALUE);
        }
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
                let skipped = ty.iter().flat_map(TypeSchema::skipped_fields);
                let skipped = skipped.map(|name| (name, NOT_SENT));
                let names = fields.into_iter().flat_map(|fields| fields.keys());
                let unknown = names.filter(|name| game.field(name).is_none());
                let unknown = unknown.map(|name| (name, NOT_DESCRIBED));
                for (name, reason) in skipped.chain(unknown) {
                    let path = match path.is_empty() {
                        true => name.clone(),
                        false => format!("{path}.{name}"),
                    };
                    self.leave_out(path, reason);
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
        if has_asset_value(scene) {
            return Err(IS_ASSET_VALUE.to_owned());
        }
        if has_unknown(scene) {
            return Err("The value in the scene is not known".to_owned());
        }
        let doubt = doubt(game, json, SentType::of(game, ty), self.registry);
        if doubt == Some(Doubt::Missing) {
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
        if self.is_same(scene, game) {
            return Ok(());
        }
        if let Some(reason) = reference_reason(game, ty, 0) {
            return Err(reason.to_owned());
        }
        let sources = field_sources(
            self.world,
            self.entity,
            &self.component,
            self.whole,
            &[path.to_owned()],
        );
        let sources = sources.map_err(|error| error.to_string())?;
        if sources.contains(&FieldSource::Unknown) {
            return Err("The scene that it comes from is not loaded".to_owned());
        }
        let start = self.start_value(path);
        let change = match start {
            Some(start) if !self.is_same(start, scene) => match self.is_same(start, game) {
                true => Change::Scene,
                false => Change::Both,
            },
            _ => {
                let reason = match doubt {
                    Some(Doubt::NotFinite) => Some(NOT_FINITE.to_owned()),
                    Some(Doubt::Hidden) => Some(HIDDEN.to_owned()),
                    Some(_) => Some(UNCLEAR.to_owned()),
                    None => self.text_problem(game, path),
                };
                let is_unknown = || {
                    let reason =
                        "The value that the game was started with is not certain. Play again to write it";
                    start.is_none().then(|| reason.to_owned())
                };
                let reason = reason.or_else(is_unknown);
                reason.map_or(Change::Game, Change::Unwritable)
            }
        };
        let text = [scene, game].map(|value| {
            let json = value_to_json(value, self.registry);
            shortened(json.to_string())
        });
        self.compared.differences.push(Difference {
            path: path.to_owned(),
            scene: clone_dynamic(scene),
            game: clone_dynamic(game),
            text,
            change,
        });
        Ok(())
    }

    fn is_same(&self, a: &dyn PartialReflect, b: &dyn PartialReflect) -> bool {
        is_same(a, b, self.registry)
    }

    /// Why a value of the game cannot be the text of a field.
    fn text_problem(&self, game: &dyn PartialReflect, path: &str) -> Option<String> {
        match replaced(self.whole, path, game) {
            Some(new) => unwritable_field_reason(self.world, &self.component, &*new, path),
            None => Some("Its value cannot be copied".to_owned()),
        }
    }

    /// The value of a field in the scene that the game was started with, or that was written since. `None`
    /// if it is not certain.
    fn start_value(&self, path: &str) -> Option<&dyn PartialReflect> {
        if let Some(written) = self.played.written(self.type_path, path) {
            return Some(written);
        }
        let whole = self.start?;
        let value = path.reflect_element(whole).ok()?;
        if has_unknown(value) {
            return None;
        }
        let is_single = parts_of(value).is_empty();
        let snapshot = &self.played.snapshot;
        let source = snapshot.field_source(self.world, &self.component, whole, path);
        let is_known = match source {
            FieldSource::Written if is_single => true,
            FieldSource::Unknown => false,
            _ if !self.played.is_include_known => false,
            FieldSource::Included if is_single => true,
            _ => matches!(self.component, SceneComponent::Own(_)) || self.played.are_defaults_known,
        };
        is_known.then_some(value)
    }
}

fn shortened(mut text: String) -> String {
    if let Some((end, _)) = text.char_indices().nth(TEXT_LENGTH) {
        text.truncate(end);
        text.push_str("...");
    }
    text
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
    compared: &Compared,
) -> Result<(), String> {
    let registry = world.resource::<AppTypeRegistry>();
    let component = key_of(world, &registry.read(), type_path);
    let label = world.get::<SceneNode>(entity).map(SceneNode::label);
    let name = ShortName(type_path);
    let label = format!("Write {name} of {}", label.unwrap_or_default());
    edit_scene(world, entity, SceneEdit::new(label), |world| {
        for Difference { path, game, .. } in compared.writable() {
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
pub fn send_to_game(world: &mut World, type_path: &str, compared: &Compared) -> Result<(), String> {
    change_remote_component(world, type_path, |value, _| {
        let mut paths = Vec::new();
        for Difference { path, scene, .. } in &compared.differences {
            let new = replaced(&**value, path, &**scene);
            *value = new.ok_or_else(|| format!("`{path}` cannot be sent"))?;
            paths.push(path.clone());
        }
        Ok(paths)
    })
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
