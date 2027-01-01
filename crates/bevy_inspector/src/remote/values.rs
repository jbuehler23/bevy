//! The components of the selected remote entity with their values, and the changes made to them.

use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_ecs::{entity::Entity, reflect::AppTypeRegistry, resource::Resource, world::World};
use bevy_log::warn;
use bevy_reflect::{
    serde::{TypedReflectDeserializer, TypedReflectSerializer},
    ParsedPath, PartialReflect, ReflectFromReflect, ReflectPath, ReflectRef, TypePath,
    TypeRegistration, TypeRegistry,
};
use bevy_remote::{
    builtin_methods::{BRP_GET_COMPONENTS_METHOD, BRP_LIST_COMPONENTS_METHOD},
    client::{BrpClient, BrpClientError},
    schemas::{
        dynamic::{json_to_dynamic, OpaqueJson},
        index::{SchemaField, SchemaRegistry, TypeSchema},
        reflect_json::value_to_json,
    },
};
use bevy_scene::SceneOrigin;
use bevy_utils::prelude::ShortName;
use serde::de::DeserializeSeed;
use serde_json::{json, Map, Value};

use super::{RemoteApps, RemoteConnections, RemoteSource};
use crate::details_panel::{
    type_at, write_described_field, write_field, ComponentDetails, ComponentKey, DetailsPanelSync,
    DetailsShownItems, FieldEdit, FieldEntry, FieldType, InspectorHiddenComponents,
};

/// The longest text that is shown for a value of a type that is not known.
const TEXT_LENGTH: usize = 200;

/// A component of a remote entity.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteComponent {
    /// The full type path of the component.
    pub type_path: String,
    /// The value as the remote app serializes it, or `None` if it cannot.
    pub value: Option<Value>,
}

/// The components of the selected remote entity, as they were read last. They are read together with the
/// entity tree.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct RemoteValues {
    pub(super) entity: Option<(RemoteSource, Entity)>,
    pub(crate) components: Vec<RemoteComponent>,
}

impl RemoteValues {
    /// The entity that the components are of. `None` while they are not read yet.
    pub fn entity(&self) -> Option<(RemoteSource, Entity)> {
        self.entity
    }

    /// The components, in no particular order.
    pub fn components(&self) -> &[RemoteComponent] {
        &self.components
    }

    /// The component with this type path.
    pub fn get(&self, type_path: &str) -> Option<&RemoteComponent> {
        let mut components = self.components.iter();
        components.find(|component| component.type_path == type_path)
    }
}

/// What is known about the type of a remote value.
#[derive(Clone, Copy)]
pub enum RemoteType<'a> {
    /// The inspector's own app has the type.
    Own(&'a TypeRegistry),
    /// The remote app described the type, see [`RemoteApp::types`](super::RemoteApp::types).
    Described(TypeSchema<'a>),
}

/// Reads the value of a component from what the remote app sent. It is a value of its own type, or a dynamic
/// one if only the remote app has the type, or has it with other fields or variants.
pub fn read_remote_value<'a>(
    component: &str,
    json: &Value,
    registry: &'a TypeRegistry,
    types: Option<&'a SchemaRegistry>,
) -> Option<(Box<dyn PartialReflect>, RemoteType<'a>)> {
    let ty = types.and_then(|types| types.get(component));
    let Some(registration) = own_type(component, ty, registry) else {
        let ty = ty?;
        return Some((json_to_dynamic(json, ty), RemoteType::Described(ty)));
    };
    let value = TypedReflectDeserializer::new(registration, registry)
        .deserialize(json)
        .ok()?;
    let value = match value.try_into_reflect() {
        Ok(value) => value,
        Err(value) => registration
            .data::<ReflectFromReflect>()?
            .from_reflect(&*value)?,
    };
    Some((value.into_partial_reflect(), RemoteType::Own(registry)))
}

/// The type with this path, unless the remote app describes it as `ty` with other fields or variants.
fn own_type<'a>(
    type_path: &str,
    ty: Option<TypeSchema<'_>>,
    registry: &'a TypeRegistry,
) -> Option<&'a TypeRegistration> {
    let own = registry.get_with_type_path(type_path)?;
    ty.is_none_or(|ty| ty.is_same_shape(own.type_info(), registry))
        .then_some(own)
}

/// Turns a value into the JSON that a remote app reads it from, or `None` if there is none for it.
fn remote_json(
    value: &dyn PartialReflect,
    ty: Option<TypeSchema<'_>>,
    registry: &TypeRegistry,
) -> Option<Value> {
    if let Some(json) = value.try_downcast_ref::<OpaqueJson>() {
        return json.0.clone();
    }
    if value.try_as_reflect().is_some() {
        return serde_json::to_value(TypedReflectSerializer::new(value, registry)).ok();
    }
    let ty = ty?;
    if ty.is_asset_handle() {
        return None;
    }
    let own = own_type(ty.type_path(), Some(ty), registry)
        .and_then(|own| own.data::<ReflectFromReflect>()?.from_reflect(value));
    if let Some(own) = own {
        return remote_json(own.as_partial_reflect(), None, registry);
    }
    let field_json = |fields: &[SchemaField<'_>], index: usize, field: &dyn PartialReflect| {
        remote_json(
            field,
            fields.get(index).and_then(|field| field.ty),
            registry,
        )
    };
    if ty.reflect_types().iter().any(|name| name == "Serialize")
        && let Some(numbers) = numbers_of(value)
    {
        return Some(numbers.into());
    }
    match value.reflect_ref() {
        ReflectRef::Struct(value) => {
            let fields = ty.fields().collect::<Vec<_>>();
            let known = |name: &str| fields.iter().find(|field| field.name == name)?.ty;
            let mut json = Map::new();
            for (name, field) in value.iter_fields() {
                json.insert(name.to_string(), remote_json(field, known(name), registry)?);
            }
            Some(json.into())
        }
        ReflectRef::TupleStruct(value) => {
            let fields = ty.fields().collect::<Vec<_>>();
            let mut json = value
                .iter_fields()
                .enumerate()
                .map(|(index, field)| field_json(&fields, index, field))
                .collect::<Option<Vec<_>>>()?;
            match json.len() {
                1 => json.pop(),
                _ => Some(json.into()),
            }
        }
        ReflectRef::Tuple(value) => {
            let fields = ty.fields().collect::<Vec<_>>();
            let values = value.iter_fields().enumerate();
            values
                .map(|(index, field)| field_json(&fields, index, field))
                .collect()
        }
        ReflectRef::List(items) => {
            let items = items.iter();
            items
                .map(|item| remote_json(item, ty.items(), registry))
                .collect()
        }
        ReflectRef::Array(items) => {
            let items = items.iter();
            items
                .map(|item| remote_json(item, ty.items(), registry))
                .collect()
        }
        ReflectRef::Enum(value) => {
            let name = value.variant_name();
            let variant = ty.variants().find(|variant| variant.name == name)?;
            let fields = variant.fields().collect::<Vec<_>>();
            let is_named = value.name_at(0).is_some();
            let mut named = Map::new();
            let mut held = Vec::new();
            for (index, field) in value.iter_fields().enumerate() {
                let json = field_json(&fields, index, field.value())?;
                match field.name() {
                    Some(name) => {
                        named.insert(name.to_string(), json);
                    }
                    None => held.push(json),
                }
            }
            let held = match held.len() {
                _ if is_named => named.into(),
                0 if ty.is_option() => return Some(Value::Null),
                0 => return Some(name.into()),
                1 => held.pop()?,
                _ => held.into(),
            };
            Some(match ty.is_option() {
                true => held,
                false => json!({ name: held }),
            })
        }
        _ => None,
    }
}

/// The numbers in a struct such as a vector or a matrix, which is sent as one array.
fn numbers_of(value: &dyn PartialReflect) -> Option<Vec<Value>> {
    let fields: Vec<_> = match value.reflect_ref() {
        ReflectRef::Struct(value) => value.iter_fields().map(|(_, field)| field).collect(),
        ReflectRef::TupleStruct(value) => value.iter_fields().collect(),
        _ => {
            let json = value_to_json(value, &TypeRegistry::empty());
            return json.is_number().then(|| alloc::vec![json]);
        }
    };
    let numbers = fields.into_iter().map(numbers_of);
    Some(numbers.collect::<Option<Vec<_>>>()?.concat())
}

/// Changes the component with the type path `component` of the entity in [`RemoteValues`], and sends the
/// fields at the paths that `change` returns to the remote app. The paths have the syntax of [`GetPath`](bevy_reflect::GetPath).
///
/// The new values are shown at once. If the remote app does not take them, that is logged and they are
/// read again. If `change` returns an error, nothing is sent and the shown values stay as they are.
pub fn change_remote_component(
    world: &mut World,
    component: &str,
    change: impl FnOnce(&mut Box<dyn PartialReflect>, RemoteType<'_>) -> Result<Vec<String>, String>,
) -> Result<(), String> {
    let values = world.get_resource::<RemoteValues>();
    let values = values.and_then(|values| Some((values.entity?, values.get(component)?)));
    let ((source, entity), shown) = values.ok_or("The component was not read yet")?;
    let json = shown.value.as_ref().ok_or("The value cannot be read")?;
    let types = types_of(world, &source);
    let registry = world.resource::<AppTypeRegistry>().clone();
    let registry = registry.read();
    let (mut value, ty) = read_remote_value(component, json, &registry, types.as_deref())
        .ok_or("The type of the component is not known")?;
    let paths = change(&mut value, ty)?;
    let schema = match ty {
        RemoteType::Own(_) => None,
        RemoteType::Described(schema) => Some(schema),
    };
    let mut changes = Vec::new();
    for path in paths {
        let unsendable = || format!("`{path}` cannot be sent");
        let accesses = ParsedPath::parse(&path).map_err(|_| unsendable())?;
        let field = accesses.reflect_element(&*value);
        let field = field.map_err(|_| unsendable())?;
        let ty = match type_at(&*value, &accesses, FieldType::Described(schema)) {
            FieldType::Described(ty) => ty,
            FieldType::Reflected(_) => None,
        };
        let json = remote_json(field, ty, &registry).ok_or_else(unsendable)?;
        changes.push((path, json));
    }
    let whole = remote_json(&*value, schema, &registry);
    let mut connections = world.resource_mut::<RemoteConnections>();
    let connection = connections.get_mut(source.subapp);
    for (path, json) in changes {
        connection.change(entity, component, path, json);
    }
    let mut values = world.resource_mut::<RemoteValues>();
    let shown = values.components.iter_mut();
    if let Some((shown, whole)) = shown
        .into_iter()
        .find(|shown| shown.type_path == component)
        .zip(whole)
    {
        shown.value = Some(whole);
    }
    if let Some(mut sync) = world.get_resource_mut::<DetailsPanelSync>() {
        sync.set_dirty();
    }
    Ok(())
}

fn types_of(world: &World, source: &RemoteSource) -> Option<alloc::sync::Arc<SchemaRegistry>> {
    world
        .get_resource::<RemoteApps>()?
        .get(source)?
        .types
        .clone()
}

/// Writes an edit of the details panel into the remote app.
pub(crate) fn write_remote_field(world: &mut World, source: &RemoteSource, edit: &FieldEdit) {
    let values = world.get_resource::<RemoteValues>();
    if values.and_then(RemoteValues::entity) != Some((*source, edit.entity)) {
        return;
    }
    let result = change_remote_component(world, &edit.component, |value, ty| {
        let is_written = match ty {
            RemoteType::Own(registry) => value
                .try_as_reflect_mut()
                .is_some_and(|value| write_field(value, &edit.path, &edit.value, registry, None)),
            RemoteType::Described(schema) => {
                write_described_field(&mut **value, &edit.path, &edit.value, schema)
            }
        };
        match is_written {
            true => Ok(alloc::vec![edit.path.clone()]),
            false => Err("The value does not fit".to_string()),
        }
    });
    let Err(problem) = result else {
        return;
    };
    warn!(
        "`{}` of `{}` was not changed in the remote app: {problem}",
        edit.path, edit.component
    );
    if let Some(mut sync) = world.get_resource_mut::<DetailsPanelSync>() {
        sync.set_dirty();
    }
}

/// The component groups of `entity`, or `None` while its components are not read yet.
pub(crate) fn remote_details(
    world: &World,
    source: &RemoteSource,
    entity: Entity,
    shown: &DetailsShownItems,
) -> Option<Vec<ComponentDetails>> {
    let values = world.get_resource::<RemoteValues>()?;
    if values.entity != Some((*source, entity)) {
        return None;
    }
    let types = types_of(world, source);
    let registry = world.get_resource::<AppTypeRegistry>()?.read();
    let hidden = world.get_resource::<InspectorHiddenComponents>();
    let is_hidden = |component: &RemoteComponent| {
        let mut hidden = hidden.into_iter().flat_map(InspectorHiddenComponents::iter);
        component.type_path == SceneOrigin::type_path()
            || hidden.any(|hidden| {
                let hidden = registry.get_type_info(hidden);
                hidden.is_some_and(|hidden| hidden.type_path() == component.type_path)
            })
    };
    let components = values.components.iter();
    let mut components = components
        .filter(|component| !is_hidden(component))
        .map(|component| {
            let path = &*component.type_path;
            let described = types.as_deref().and_then(|types| types.get(path));
            let own = registry.get_with_type_path(path);
            let name = own.map(|own| own.type_info().type_path_table().short_path().to_string());
            let name = name
                .or_else(|| Some(described?.short_path().to_string()))
                .unwrap_or_else(|| ShortName(path).to_string());
            ComponentDetails {
                id: None,
                key: ComponentKey::from(path),
                name,
                memory: String::new(),
                fields: rows(component, &registry, types.as_deref(), shown),
                ticks: None,
            }
        })
        .collect::<Vec<_>>();
    components.sort_by(|left, right| (&left.name, &left.key).cmp(&(&right.name, &right.key)));
    Some(components)
}

fn rows(
    component: &RemoteComponent,
    registry: &TypeRegistry,
    types: Option<&SchemaRegistry>,
    shown: &DetailsShownItems,
) -> Vec<FieldEntry> {
    let path = &*component.type_path;
    let Some(json) = &component.value else {
        return alloc::vec![FieldEntry::text(
            "value",
            "The app does not send it".to_string()
        )];
    };
    let mut rows = match read_remote_value(path, json, registry, types) {
        Some((value, RemoteType::Own(registry))) => shown.field_entries(path, &*value, registry),
        Some((value, RemoteType::Described(ty))) => {
            shown.described_field_entries(path, &*value, ty)
        }
        None => {
            let mut text = json.to_string();
            if let Some((end, _)) = text.char_indices().nth(TEXT_LENGTH) {
                text.truncate(end);
                text.push_str("...");
            }
            alloc::vec![FieldEntry::text("value", text)]
        }
    };
    for row in &mut rows {
        row.items = None;
        row.item = None;
    }
    rows
}

/// Reads the components of `entity`. Returns `None` if the app does not have it or does not offer the
/// methods.
pub(super) async fn read_components(
    client: &BrpClient,
    entity: Entity,
) -> Result<Option<Vec<RemoteComponent>>, BrpClientError> {
    let call = async |method: &str, params: Value| match client.call(method, Some(params)).await {
        Ok(answer) => Ok(Some(answer)),
        Err(BrpClientError::Remote(_)) => Ok(None),
        Err(error) => Err(error),
    };
    let listed = call(BRP_LIST_COMPONENTS_METHOD, json!({ "entity": entity })).await?;
    let Some(listed) = listed else {
        return Ok(None);
    };
    let paths: Vec<String> = serde_json::from_value(listed)?;
    let params = json!({ "entity": entity, "components": paths });
    let answer = call(BRP_GET_COMPONENTS_METHOD, params).await?;
    Ok(answer.map(|answer| parse_components(answer, paths)))
}

fn parse_components(mut answer: Value, listed: Vec<String>) -> Vec<RemoteComponent> {
    let sent = match answer.get_mut("components").map(Value::take) {
        Some(Value::Object(sent)) => sent,
        _ => Map::new(),
    };
    let missing = listed.into_iter().filter(|path| !sent.contains_key(path));
    let missing = missing.map(|type_path| RemoteComponent {
        type_path,
        value: None,
    });
    let missing = missing.collect::<Vec<_>>();
    let sent = sent.into_iter().map(|(type_path, value)| RemoteComponent {
        type_path,
        value: Some(value),
    });
    sent.chain(missing).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        details_panel::FieldValue,
        remote::{
            poll_remote_connections, source::tests::test_world, sync_remote_sources,
            sync_remote_worlds, RemoteApp, RemoteConnectionState,
        },
        InspectableEntity, InspectorSelection, InspectorSource, InspectorSources,
    };
    use alloc::sync::Arc;
    use bevy_app::{App, TaskPoolPlugin};
    use bevy_ecs::{component::Component, name::Name, reflect::ReflectComponent};
    use bevy_math::Vec3;
    use bevy_reflect::{prelude::ReflectDefault, GetTypeRegistration, Reflect, TypeRegistryArc};
    use bevy_remote::{
        http::{HostPort, RemoteHttpPlugin},
        schemas::SchemaTypesMetadata,
        RemotePlugin,
    };
    use bevy_time::{Real, Time};
    use bevy_ui_widgets::NumericValue;
    use core::time::Duration;
    use std::{thread, time::Instant};

    #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Component, Default)]
    struct Spring {
        stiffness: f32,
        rest: Vec3,
        kind: Kind,
        knots: Vec<Knot>,
        ends: (f32, u8),
    }

    #[derive(Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Default)]
    enum Kind {
        #[default]
        Soft,
        Hard(f32),
        Tuned {
            at: Vec3,
            for_: Option<u8>,
        },
    }

    #[derive(Reflect, Default, Clone, PartialEq, Debug)]
    #[reflect(Default)]
    struct Knot(Vec3);

    #[derive(Component)]
    struct Secret;

    /// The types of an app, and of an inspector that was built with other features.
    mod other {
        use super::*;

        #[derive(Component, Reflect, Default, Clone, PartialEq, Debug)]
        #[reflect(Component, Default)]
        pub struct Spring {
            pub stiffness: f32,
            pub damping: f32,
            pub kind: Kind,
            pub knots: Vec<Knot>,
        }

        #[derive(Reflect, Default, Clone, PartialEq, Debug)]
        #[reflect(Default)]
        pub enum Kind {
            #[default]
            Soft,
            Bent {
                by: f32,
            },
        }

        pub mod own {
            use super::*;

            #[derive(Component, Reflect, Default)]
            #[reflect(Component, Default)]
            #[type_path = "bevy_inspector::remote::values::tests::other"]
            pub struct Spring {
                stiffness: f32,
                rest: Vec3,
                kind: Kind,
                knots: Vec<Knot>,
            }

            #[derive(Reflect, Default)]
            #[reflect(Default)]
            #[type_path = "bevy_inspector::remote::values::tests::other"]
            pub enum Kind {
                #[default]
                Soft,
            }
        }
    }

    fn spring() -> Spring {
        Spring {
            stiffness: 0.1,
            rest: Vec3::new(1.0, 2.0, 0.3),
            kind: Kind::Tuned {
                at: Vec3::X,
                for_: Some(3),
            },
            knots: alloc::vec![Knot(Vec3::Y), Knot(Vec3::Z)],
            ends: (0.5, 3),
        }
    }

    struct Pair {
        app: App,
        world: World,
        source: RemoteSource,
    }

    impl Pair {
        /// An app with a server, and an inspector that knows its types or has them described.
        fn new(is_described: bool, setup: impl FnOnce(&mut World)) -> Self {
            let registry = TypeRegistryArc::default();
            if !is_described {
                registry.write().register::<Spring>();
            }
            Self::of::<Spring>(is_described, AppTypeRegistry(registry), setup)
        }

        /// An app with the type `C`, and an inspector with the types in `own`.
        fn of<C: GetTypeRegistration>(
            is_described: bool,
            own: AppTypeRegistry,
            setup: impl FnOnce(&mut World),
        ) -> Self {
            let mut app = App::new();
            app.add_plugins((
                TaskPoolPlugin::default(),
                RemotePlugin::default(),
                RemoteHttpPlugin::default().with_port(0),
            ))
            .register_type::<C>()
            .register_type::<Name>();
            app.finish();
            app.cleanup();
            app.update();
            setup(app.world_mut());
            let port = app.world().resource::<HostPort>().0;
            let source = RemoteSource::localhost(port);

            let mut world = test_world();
            world.init_resource::<RemoteValues>();
            world.init_resource::<Time<Real>>();
            world.insert_resource(InspectorSources::remote_main("127.0.0.1", port));
            if is_described {
                let registry = app.world().resource::<AppTypeRegistry>().read();
                let types = SchemaRegistry::from_type_registry(
                    &registry,
                    &SchemaTypesMetadata::default(),
                    app.world().components(),
                );
                let mut apps = RemoteApps::default();
                let types = Some(Arc::new(types));
                apps.insert(
                    source,
                    RemoteApp {
                        types,
                        ..Default::default()
                    },
                );
                world.insert_resource(apps);
            }
            world.insert_resource(own);
            Self { app, world, source }
        }

        fn select(&mut self, entity: Entity) {
            let selected = InspectableEntity::new(entity, InspectorSource::Remote(self.source));
            self.world.resource_mut::<InspectorSelection>().0 = Some(selected);
        }

        fn run_until(&mut self, is_done: impl Fn(&Self) -> bool) {
            let started = Instant::now();
            loop {
                self.app.update();
                self.world.resource_mut::<Time<Real>>().update();
                self.world.run_system_cached(sync_remote_sources).unwrap();
                self.world
                    .run_system_cached(poll_remote_connections)
                    .unwrap();
                self.world.run_system_cached(sync_remote_worlds).unwrap();
                if is_done(self) {
                    return;
                }
                let state = &self.world.resource::<RemoteConnections>().main.state;
                assert!(started.elapsed() < Duration::from_secs(20), "{state:?}");
                thread::sleep(Duration::from_millis(1));
            }
        }

        fn is_connected(&self) -> bool {
            let state = &self.world.resource::<RemoteConnections>().main.state;
            matches!(state, RemoteConnectionState::Connected { .. })
        }

        fn show(&mut self, entity: Entity) {
            self.run_until(Self::is_connected);
            self.select(entity);
            self.run_until(|pair| {
                let shown = pair.world.resource::<RemoteValues>().entity();
                shown == Some((pair.source, entity))
            });
        }

        fn spring(&self, entity: Entity) -> Spring {
            self.app.world().get::<Spring>(entity).unwrap().clone()
        }

        fn rows(&self, entity: Entity) -> Vec<(String, FieldValue)> {
            let shown = DetailsShownItems::default();
            let groups = remote_details(&self.world, &self.source, entity, &shown).unwrap();
            let spring = groups.into_iter().find(|group| group.name == "Spring");
            let rows = spring.unwrap().fields.into_iter();
            rows.map(|row| (row.path, row.value)).collect()
        }

        fn edit(&mut self, entity: Entity, path: &str, value: FieldValue) {
            self.edit_of::<Spring>(entity, path, value);
        }

        fn edit_of<C: TypePath>(&mut self, entity: Entity, path: &str, value: FieldValue) {
            let edit = FieldEdit {
                entity,
                source: InspectorSource::Remote(self.source),
                component: C::type_path().to_string(),
                path: path.to_string(),
                value,
                others: Vec::new(),
                is_at_start: false,
                is_final: true,
            };
            let source = self.source;
            write_remote_field(&mut self.world, &source, &edit);
        }
    }

    fn number(value: f32) -> FieldValue {
        FieldValue::Number(NumericValue::F32(value))
    }

    #[test]
    fn values_of_the_selected_entity_are_read_and_changed() {
        for is_described in [false, true] {
            let mut entity = Entity::PLACEHOLDER;
            let mut pair = Pair::new(is_described, |world| {
                entity = world.spawn((spring(), Name::new("Door"), Secret)).id();
            });
            pair.show(entity);
            let rows = pair.rows(entity);
            let value = |path: &str| {
                let row = rows.iter().find(|(found, _)| found == path);
                row.unwrap_or_else(|| panic!("{path} in {rows:?}"))
                    .1
                    .clone()
            };
            assert_eq!(value("stiffness"), number(0.1));
            assert_eq!(value("rest.z"), number(0.3));
            assert_eq!(value("kind.at.x"), number(1.0));
            let secret = pair.world.resource::<RemoteValues>();
            let secret = secret.components().iter();
            let secret = secret.filter(|component| component.value.is_none());
            assert_eq!(secret.count(), 1, "described: {is_described}");

            pair.edit(entity, "stiffness", number(2.7));
            pair.edit(entity, "rest.y", number(7.5));
            pair.edit(entity, "kind.at.x", number(4.0));
            pair.edit(entity, "knots[1].0.x", number(5.0));
            assert_eq!(
                pair.rows(entity)[0].1,
                number(2.7),
                "shown before the answer"
            );
            let expected = Spring {
                stiffness: 2.7,
                rest: Vec3::new(1.0, 7.5, 0.3),
                kind: Kind::Tuned {
                    at: Vec3::new(4.0, 0.0, 0.0),
                    for_: Some(3),
                },
                knots: alloc::vec![Knot(Vec3::Y), Knot(Vec3::new(5.0, 0.0, 1.0))],
                ends: (0.5, 3),
            };
            pair.run_until(|pair| pair.spring(entity) == expected);

            let variants = ["Soft", "Hard", "Tuned"].map(String::from).to_vec();
            let selected = 1;
            pair.edit(entity, "kind", FieldValue::Variant { variants, selected });
            pair.run_until(|pair| pair.spring(entity).kind == Kind::Hard(0.0));
        }
    }

    #[test]
    fn whole_fields_can_be_sent() {
        for is_described in [false, true] {
            let mut entity = Entity::PLACEHOLDER;
            let mut pair = Pair::new(is_described, |world| {
                entity = world.spawn(Spring::default()).id();
            });
            pair.show(entity);
            let path = Spring::type_path();
            let sent = change_remote_component(&mut pair.world, path, |value, _| {
                let new = spring();
                let ReflectRef::Struct(new) = new.reflect_ref() else {
                    unreachable!();
                };
                let paths = ["rest", "kind", "knots", "ends"];
                for path in paths {
                    let path = ParsedPath::parse(path).unwrap();
                    let field = path.reflect_element_mut(&mut **value).unwrap();
                    let new = path.reflect_element(new.as_partial_reflect()).unwrap();
                    field.try_apply(new).unwrap();
                }
                Ok(paths.map(String::from).to_vec())
            });
            sent.unwrap();
            let expected = Spring {
                stiffness: 0.0,
                ..spring()
            };
            pair.run_until(|pair| pair.spring(entity) == expected);
        }
    }

    #[test]
    fn a_change_that_fails_halfway_leaves_the_values_as_they_are() {
        for is_described in [false, true] {
            let mut entity = Entity::PLACEHOLDER;
            let mut pair = Pair::new(is_described, |world| {
                entity = world.spawn(spring()).id();
            });
            pair.show(entity);
            let before = pair.world.resource::<RemoteValues>().clone();
            let path = Spring::type_path();
            let failed = change_remote_component(&mut pair.world, path, |value, _| {
                let path = ParsedPath::parse("stiffness").unwrap();
                let stiffness = path.reflect_element_mut(&mut **value).unwrap();
                stiffness.try_apply(&9.0_f32).unwrap();
                Err("The rest does not fit".to_string())
            });
            assert_eq!(failed, Err("The rest does not fit".to_string()));
            assert_eq!(*pair.world.resource::<RemoteValues>(), before);
            pair.edit(entity, "rest.y", number(7.5));
            pair.run_until(|pair| pair.spring(entity).rest.y == 7.5);
            assert_eq!(pair.spring(entity).stiffness, 0.1);
        }
    }

    #[test]
    fn a_change_the_app_makes_later_is_shown() {
        let mut entity = Entity::PLACEHOLDER;
        let mut pair = Pair::new(false, |world| {
            entity = world.spawn(spring()).id();
        });
        pair.show(entity);
        pair.edit(entity, "stiffness", number(2.0));
        pair.run_until(|pair| pair.spring(entity).stiffness == 2.0);
        let mut spring = pair.app.world_mut().get_mut::<Spring>(entity).unwrap();
        spring.stiffness = 9.0;
        pair.run_until(|pair| pair.rows(entity)[0].1 == number(9.0));
    }

    #[test]
    fn a_change_reaches_an_app_that_is_no_longer_shown() {
        let mut entity = Entity::PLACEHOLDER;
        let mut pair = Pair::new(false, |world| {
            entity = world.spawn(spring()).id();
        });
        pair.show(entity);
        pair.edit(entity, "stiffness", number(2.0));
        pair.world.insert_resource(InspectorSources::local());
        pair.run_until(|pair| pair.spring(entity).stiffness == 2.0);
    }

    #[test]
    fn nothing_is_read_or_changed_after_the_selection_is_gone() {
        let mut entity = Entity::PLACEHOLDER;
        let mut pair = Pair::new(false, |world| {
            entity = world.spawn(spring()).id();
        });
        pair.show(entity);
        pair.world.resource_mut::<InspectorSelection>().0 = None;
        pair.run_until(|pair| {
            let values = pair.world.resource::<RemoteValues>();
            values.entity().is_none() && values.components().is_empty()
        });
        let result =
            change_remote_component(&mut pair.world, Spring::type_path(), |_, _| unreachable!());
        assert!(result.is_err());
    }

    #[test]
    fn a_type_that_the_app_has_with_other_fields_is_read_as_described() {
        let mut entity = Entity::PLACEHOLDER;
        let mut expected = other::Spring {
            stiffness: 1.0,
            damping: 0.5,
            kind: other::Kind::Bent { by: 2.0 },
            knots: alloc::vec![Knot(Vec3::Y)],
        };
        let spring = expected.clone();
        let registry = TypeRegistryArc::default();
        registry.write().register::<other::own::Spring>();
        let registry = AppTypeRegistry(registry);
        let mut pair = Pair::of::<other::Spring>(true, registry, |world| {
            entity = world.spawn(spring).id();
        });
        pair.show(entity);
        let rows = pair.rows(entity).into_iter().map(|(path, _)| path);
        let rows = rows.collect::<Vec<_>>();
        assert!(rows.contains(&"damping".to_string()), "{rows:?}");
        assert!(!rows.contains(&"rest.x".to_string()), "{rows:?}");

        pair.edit_of::<other::Spring>(entity, "stiffness", number(3.0));
        pair.edit_of::<other::Spring>(entity, "damping", number(0.7));
        pair.edit_of::<other::Spring>(entity, "kind.by", number(4.0));
        pair.edit_of::<other::Spring>(entity, "knots[0].0.x", number(5.0));
        expected = other::Spring {
            stiffness: 3.0,
            damping: 0.7,
            kind: other::Kind::Bent { by: 4.0 },
            knots: alloc::vec![Knot(Vec3::new(5.0, 1.0, 0.0))],
        };
        pair.run_until(|pair| pair.app.world().get::<other::Spring>(entity).unwrap() == &expected);
    }
}
