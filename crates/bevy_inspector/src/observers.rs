//! The observers of a world, read into records the inspector and other tools can show.
//!
//! [`observer_records`] reads every [`Observer`] of a world into an [`ObserverRecord`]: the
//! observer entity, the name of its system, the events it watches, the components it is scoped to
//! and the entities it watches, or none for a global observer. [`ObserverReader`] reads one
//! observer at a time, and tells whose an observer is without reading its names or labels.
//!
//! Only watched entities that still exist count. The ECS keeps a despawned entity in an
//! observer's watched list, so a record leaves it out, and an observer whose watched entities are
//! all gone watches "no live entity". A record lists the labels of the first
//! [`MAX_LISTED_TARGETS`] live entities in the order they were added, and counts the rest.
//!
//! System names, and the names of events other than the lifecycle events, come from
//! [`DebugName`], which is only filled in with the `debug` cargo feature (part of the `dev`
//! feature of `bevy`). Without it, an observer is named after its entity, an event other than a
//! lifecycle event is named `Event` and the index of its key, and no observer is told apart as
//! [`ObserverOrigin::Engine`].
//!
//! [`ObserverOrigin`] sorts observers into the app's own, the engine's and the inspector's own:
//!
//! - An observer is the inspector's own when the observer entity is part of the inspector's UI, or
//!   when it watches live entities and every one of them is. The inspector's UI is what the entity
//!   tree leaves out as such: entities below one with
//!   [`InspectorUi`](crate::entity_tree::InspectorUi), and popups anchored to them.
//! - Otherwise, with names, it is an engine observer when its system is in the `bevy` crate or a
//!   crate whose name starts with `bevy_`. That includes the global observers of the inspector,
//!   feathers and the UI widgets, and third-party crates named that way. An observer made with
//!   [`Observer::with_dynamic_runner`] is not: its system is a closure inside `bevy_ecs` whatever
//!   code made it, so it is the app's.
//! - Every other observer is the app's.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::fmt::Write;

use bevy_dev_tools::inspection::label_resolution::LabelResolutionRegistry;
use bevy_ecs::{
    component::{ComponentId, ComponentInfo},
    entity::Entity,
    event::EventKey,
    lifecycle::{ADD, DESPAWN, DISCARD, INSERT, REMOVE},
    observer::Observer,
    reflect::AppTypeRegistry,
    world::World,
};
use bevy_utils::{prelude::ShortName, DebugName};

use crate::entity_tree::{entity_label, is_inspector_ui};

/// The most watched entities an [`ObserverRecord`] lists by label.
pub const MAX_LISTED_TARGETS: usize = 10;

/// What an [`Observer`] of a world watches and runs, read by [`observer_records`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObserverRecord {
    /// The observer entity.
    pub entity: Entity,
    /// The short name of the observer's system, keeping the function a closure is in. Without
    /// names it is `Observer` and the observer entity.
    pub system: String,
    /// The full name of the observer's system.
    pub system_path: String,
    /// The events the observer watches.
    pub events: Vec<ObservedEvent>,
    /// The components the observer is scoped to, empty when it runs for any.
    pub components: Vec<ObservedComponent>,
    /// The entities the observer watches.
    pub targets: ObserverTargets,
    /// Whether the observer is the app's, the engine's or the inspector's own.
    pub origin: ObserverOrigin,
}

/// An event an observer watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedEvent {
    /// The key the event is triggered under.
    pub key: EventKey,
    /// The short name of the event type, such as `Add` or `Explode`.
    pub name: String,
    /// The full path of the event type.
    pub path: String,
}

/// A component an observer is scoped to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedComponent {
    /// The id of the component.
    pub id: ComponentId,
    /// The short name of the component type.
    pub name: String,
    /// The full path of the component type.
    pub path: String,
}

/// The entities an observer watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObserverTargets {
    /// The observer runs for its events whatever entity they target.
    Global,
    /// The observer runs only for events that target the entities it watches.
    Entities {
        /// The number of watched entities that still exist.
        live: usize,
        /// The first [`MAX_LISTED_TARGETS`] of them, in the order they were added.
        listed: Vec<ObservedTarget>,
    },
}

/// An entity an observer watches, and its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedTarget {
    /// The watched entity.
    pub entity: Entity,
    /// The label the entity tree shows for it.
    pub label: String,
}

/// Whose an observer is. See the [module docs](self) for the rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ObserverOrigin {
    /// An observer of the app.
    #[default]
    App,
    /// An observer whose system is in a `bevy` crate.
    Engine,
    /// An observer of the inspector itself.
    Inspector,
}

impl ObserverTargets {
    /// The listed watched entities, empty for a global observer.
    pub fn listed(&self) -> &[ObservedTarget] {
        match self {
            Self::Global => &[],
            Self::Entities { listed, .. } => listed,
        }
    }

    /// The number of watched entities that still exist, zero for a global observer.
    pub fn live(&self) -> usize {
        match self {
            Self::Global => 0,
            Self::Entities { live, .. } => *live,
        }
    }

    /// The live watched entities beyond the listed ones.
    pub fn unlisted(&self) -> usize {
        self.live() - self.listed().len()
    }

    /// `"global"`, the label of the only live watched entity, the number of live watched
    /// entities, or `"no live entity"`.
    pub fn summary(&self) -> String {
        match (self, self.listed()) {
            (Self::Global, _) => "global".to_string(),
            (_, []) => "no live entity".to_string(),
            (_, [target]) if self.live() == 1 => target.label.clone(),
            _ => format!("{} entities", self.live()),
        }
    }
}

impl ObserverRecord {
    /// The events, the component scope in parentheses, and the target summary, as in
    /// `Add (Health) -> Player`.
    pub fn summary(&self) -> String {
        let mut summary = join(self.events.iter().map(|event| event.name.as_str()));
        if !self.components.is_empty() {
            let scope = join(self.components.iter().map(|c| c.name.as_str()));
            let _ = write!(summary, " ({scope})");
        }
        let _ = write!(summary, " -> {}", self.targets.summary());
        summary
    }

    /// A label and a value for the system, each event, each component, each listed target and
    /// the observer entity, with full paths. Unlisted targets are counted on one line.
    pub fn description_lines(&self) -> Vec<(&'static str, String)> {
        let mut lines = alloc::vec![("System", self.system_path.clone())];
        lines.extend(
            self.events
                .iter()
                .map(|event| ("Event", event.path.clone())),
        );
        lines.extend(
            self.components
                .iter()
                .map(|component| ("Component", component.path.clone())),
        );
        match &self.targets {
            ObserverTargets::Global => lines.push(("Target", "any entity (global)".into())),
            ObserverTargets::Entities { listed, .. } => {
                lines.extend(
                    listed
                        .iter()
                        .map(|target| ("Target", format!("{} ({})", target.label, target.entity))),
                );
                match self.targets.unlisted() {
                    0 if listed.is_empty() => lines.push(("Target", "no live entity".into())),
                    0 => {}
                    more => lines.push(("Target", format!("and {more} more"))),
                }
            }
        }
        lines.push(("Observer", self.entity.to_string()));
        lines
    }

    /// The [`description_lines`](Self::description_lines) as text, one `label: value` per line.
    pub fn description(&self) -> String {
        let mut text = String::new();
        for (index, (label, value)) in self.description_lines().iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            let _ = write!(text, "{label}: {value}");
        }
        text
    }
}

fn join<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut joined = String::new();
    for (index, name) in names.enumerate() {
        if index > 0 {
            joined.push_str(", ");
        }
        joined.push_str(name);
    }
    joined
}

/// The watched entities of `observer` that still exist in `world`, in the order they were added.
pub fn live_targets<'a>(
    world: &'a World,
    observer: &'a Observer,
) -> impl Iterator<Item = Entity> + 'a {
    observer
        .descriptor()
        .entities()
        .iter()
        .copied()
        .filter(|target| world.get_entity(*target).is_ok())
}

/// Reads the observers of a world.
///
/// [`origin`](Self::origin) only walks the ancestors of the observer and of the entities it
/// watches, and reads the system name without copying it. [`record`](Self::record) also builds
/// the names of the events and components, and resolves the labels of the listed targets.
#[derive(Clone, Copy)]
pub struct ObserverReader<'w> {
    world: &'w World,
    priorities: Option<&'w LabelResolutionRegistry>,
    names: bool,
}

impl<'w> ObserverReader<'w> {
    /// A reader of `world`, with names when the `debug` feature fills in [`DebugName`].
    pub fn new(world: &'w World) -> Self {
        Self {
            world,
            priorities: world.get_resource::<LabelResolutionRegistry>(),
            names: DebugName::ENABLED,
        }
    }

    /// Reads names only when `names` is set, as without the `debug` feature when it is not.
    pub(crate) fn with_names(mut self, names: bool) -> Self {
        self.names = names && DebugName::ENABLED;
        self
    }

    /// Whether system and event names are read.
    pub fn names(&self) -> bool {
        self.names
    }

    /// The world the reader reads.
    pub fn world(&self) -> &'w World {
        self.world
    }

    /// Whose the observer on `entity` is. See the [module docs](self) for the rule.
    pub fn origin(&self, entity: Entity, observer: &Observer) -> ObserverOrigin {
        let world = self.world;
        let mut live = live_targets(world, observer).peekable();
        let watches_live = live.peek().is_some();
        if is_inspector_ui(world, entity)
            || (watches_live && live.all(|target| is_inspector_ui(world, target)))
        {
            ObserverOrigin::Inspector
        } else if self.names && is_engine_system(&observer.system_name()) {
            ObserverOrigin::Engine
        } else {
            ObserverOrigin::App
        }
    }

    /// Reads the observer on `entity`.
    pub fn record(&self, entity: Entity, observer: &Observer) -> ObserverRecord {
        let world = self.world;
        let descriptor = observer.descriptor();
        let (system, system_path) = if self.names {
            let path = observer.system_name().to_string();
            (system_short_name(&path), path)
        } else {
            (
                format!("Observer {entity}"),
                "unknown without the debug feature".to_string(),
            )
        };
        let targets = if descriptor.entities().is_empty() {
            ObserverTargets::Global
        } else {
            let mut live = 0;
            let mut listed = Vec::new();
            for target in live_targets(world, observer) {
                live += 1;
                if listed.len() < MAX_LISTED_TARGETS {
                    listed.push(ObservedTarget {
                        entity: target,
                        label: entity_label(world, self.priorities, target),
                    });
                }
            }
            ObserverTargets::Entities { live, listed }
        };
        ObserverRecord {
            entity,
            system,
            system_path,
            events: descriptor
                .event_keys()
                .iter()
                .map(|key| self.event(*key))
                .collect(),
            components: descriptor
                .components()
                .iter()
                .map(|id| self.component(*id))
                .collect(),
            targets,
            origin: self.origin(entity, observer),
        }
    }

    /// The names of the event triggered under `key`.
    ///
    /// The lifecycle events are named after their
    /// [`EventPattern`](bevy_ecs::event::EventPattern) types, such as `Add` and `Despawn`. Other
    /// events are named after their event type, taken from the debug name of the component the
    /// world registered for the key, or `Event` and the index of that component without names.
    pub fn event(&self, key: EventKey) -> ObservedEvent {
        if let Some(name) = lifecycle_name(key) {
            return ObservedEvent {
                key,
                name: name.to_string(),
                path: format!("bevy_ecs::lifecycle::{name}"),
            };
        }
        let path = self
            .world
            .components()
            .get_info(key.component_id())
            .filter(|_| self.names)
            .map(|info| event_type_path(&ComponentInfo::name(info)).to_string())
            .unwrap_or_else(|| format!("Event {}", key.component_id().index()));
        ObservedEvent {
            key,
            name: ShortName(&path).to_string(),
            path,
        }
    }

    /// The names of the component `id`, from the type registry where it is registered.
    fn component(&self, id: ComponentId) -> ObservedComponent {
        let world = self.world;
        let info = world.components().get_info(id);
        let registered = info.and_then(ComponentInfo::type_id).and_then(|type_id| {
            let registry = world.get_resource::<AppTypeRegistry>()?.read();
            let table = registry.get(type_id)?.type_info().type_path_table();
            Some((table.short_path().to_string(), table.path().to_string()))
        });
        let (name, path) = match (registered, info) {
            (Some(names), _) => names,
            (None, Some(info)) if self.names => {
                let path = ComponentInfo::name(info).to_string();
                (ShortName(&path).to_string(), path)
            }
            _ => {
                let name = format!("Component {}", id.index());
                (name.clone(), name)
            }
        };
        ObservedComponent { id, name, path }
    }
}

/// Reads every observer of `world`, sorted by short system name, then full system name, then
/// observer entity. Without names they are sorted by entity, with global observers of events
/// other than the lifecycle events last.
///
/// It queries the entities with an [`Observer`] and resolves the labels of the entities they
/// watch, so its cost grows with the number of observers.
pub fn observer_records(world: &World) -> Vec<ObserverRecord> {
    let Some(mut query) = world.try_query::<(Entity, &Observer)>() else {
        return Vec::new();
    };
    let reader = ObserverReader::new(world);
    let mut records: Vec<(ObserverSortKey, ObserverRecord)> = query
        .iter(world)
        .map(|(entity, observer)| {
            (
                ObserverSortKey::new(&reader, entity, observer),
                reader.record(entity, observer),
            )
        })
        .collect();
    records.sort_by(|a, b| a.0.cmp(&b.0));
    records.into_iter().map(|(_, record)| record).collect()
}

/// Reads the observer on `entity`, or `None` when it has no [`Observer`].
pub fn observer_record(world: &World, entity: Entity) -> Option<ObserverRecord> {
    let observer = world.get::<Observer>(entity)?;
    Some(ObserverReader::new(world).record(entity, observer))
}

/// Whose the observer on `entity` is. See the [module docs](self) for the rule.
pub fn observer_origin(world: &World, entity: Entity, observer: &Observer) -> ObserverOrigin {
    ObserverReader::new(world).origin(entity, observer)
}

/// The names of the event triggered under `key`. See [`ObserverReader::event`].
pub fn observed_event(world: &World, key: EventKey) -> ObservedEvent {
    ObserverReader::new(world).event(key)
}

/// The order of observers in [`observer_records`], built without reading their records.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ObserverSortKey {
    unnamed_global: bool,
    system: String,
    system_path: String,
    entity: (u32, u32),
}

impl ObserverSortKey {
    pub(crate) fn new(reader: &ObserverReader, entity: Entity, observer: &Observer) -> Self {
        let entity_order = (entity.index().index(), entity.generation().to_bits());
        if reader.names {
            let path = observer.system_name().to_string();
            Self {
                unnamed_global: false,
                system: system_short_name(&path),
                system_path: path,
                entity: entity_order,
            }
        } else {
            let descriptor = observer.descriptor();
            Self {
                unnamed_global: descriptor.entities().is_empty()
                    && descriptor
                        .event_keys()
                        .iter()
                        .all(|key| lifecycle_name(*key).is_none()),
                system: String::new(),
                system_path: String::new(),
                entity: entity_order,
            }
        }
    }
}

fn lifecycle_name(key: EventKey) -> Option<&'static str> {
    [
        (ADD, "Add"),
        (INSERT, "Insert"),
        (DISCARD, "Discard"),
        (REMOVE, "Remove"),
        (DESPAWN, "Despawn"),
    ]
    .into_iter()
    .find_map(|(lifecycle, name)| (lifecycle == key).then_some(name))
}

/// Whether the system named `path` is in the `bevy` crate or a crate whose name starts with
/// `bevy_`, and is not the closure [`Observer::with_dynamic_runner`] gives every dynamic observer.
pub(crate) fn is_engine_system(path: &str) -> bool {
    let system_crate = crate_of(path);
    (system_crate == "bevy" || system_crate.starts_with("bevy_")) && !is_dynamic_runner(path)
}

fn is_dynamic_runner(path: &str) -> bool {
    crate_of(path) == "bevy_ecs" && path.contains("::Observer::with_dynamic_runner::")
}

/// The event type inside the name of the component an event key is registered as, or `name`
/// itself for a key registered some other way.
fn event_type_path(name: &str) -> &str {
    name.split_once("EventWrapperComponent<")
        .filter(|(prefix, _)| prefix.is_empty() || prefix.ends_with("::"))
        .and_then(|(_, rest)| rest.strip_suffix('>'))
        .unwrap_or(name)
}

/// The short name of a system, keeping the function a closure is defined in, as in
/// `setup::{{closure}}`.
pub(crate) fn system_short_name(path: &str) -> String {
    const CLOSURE: &str = "::{{closure}}";
    let mut base = path;
    let mut closures = 0;
    while let Some(rest) = base.strip_suffix(CLOSURE) {
        base = rest;
        closures += 1;
    }
    let mut short = ShortName(base).to_string();
    for _ in 0..closures {
        short.push_str(CLOSURE);
    }
    short
}

/// The crate of a type or function path: its first path segment, past any leading `<` or `&`.
fn crate_of(path: &str) -> &str {
    let path = path.trim_start_matches(['<', '&', '*', '(', ' ']);
    let end = path
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(path.len());
    &path[..end]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::entity_tree::InspectorUi;
    use bevy_ecs::{
        component::Component,
        event::{EntityEvent, Event},
        hierarchy::ChildOf,
        lifecycle::Add,
        name::Name,
        observer::{ObservedBy, On},
    };

    #[derive(Event)]
    struct Explode;

    #[derive(EntityEvent)]
    struct Ping {
        entity: Entity,
    }

    #[derive(Component)]
    struct Health;

    fn on_explode(_: On<Explode>) {}

    fn on_health_added(_: On<Add<Health>>) {}

    fn on_ping(_: On<Ping>) {}

    fn record_of(world: &World, entity: Entity) -> ObserverRecord {
        observer_record(world, entity).unwrap()
    }

    fn unnamed_record_of(world: &World, entity: Entity) -> ObserverRecord {
        ObserverReader::new(world)
            .with_names(false)
            .record(entity, world.get::<Observer>(entity).unwrap())
    }

    fn observer_of(world: &World, target: Entity) -> Entity {
        world.get::<ObservedBy>(target).unwrap().get()[0]
    }

    /// Despawns `entity` and spawns a new entity at its index.
    pub(crate) fn reuse_index(world: &mut World, entity: Entity) -> Entity {
        let next = Entity::from_index_and_generation(
            entity.index(),
            entity.generation().after_versions(1),
        );
        world.despawn_no_free(entity).unwrap();
        world.spawn_empty_at(next).unwrap().id()
    }

    fn listed(record: &ObserverRecord) -> Vec<Entity> {
        record
            .targets
            .listed()
            .iter()
            .map(|target| target.entity)
            .collect()
    }

    #[test]
    fn a_global_observer_on_a_user_event_is_named_after_its_system_and_event() {
        let mut world = World::new();
        let observer = world.add_observer(on_explode).id();
        world.flush();

        let record = record_of(&world, observer);
        assert_eq!(record.system, "on_explode");
        assert!(record.system_path.ends_with("observers::tests::on_explode"));
        assert_eq!(record.events.len(), 1);
        assert_eq!(record.events[0].name, "Explode");
        assert!(record.events[0].path.ends_with("observers::tests::Explode"));
        assert!(record.components.is_empty());
        assert_eq!(record.targets, ObserverTargets::Global);
        assert_eq!(record.summary(), "Explode -> global");
        assert!(record.description().contains("Target: any entity (global)"));
    }

    #[test]
    fn an_entity_observer_on_a_lifecycle_event_shows_its_component_scope_and_target() {
        let mut world = World::new();
        let player = world.spawn(Name::new("Player")).id();
        world.entity_mut(player).observe(on_health_added);
        world.flush();
        let observer = observer_of(&world, player);

        let record = record_of(&world, observer);
        assert_eq!(record.events[0].name, "Add");
        assert_eq!(record.events[0].path, "bevy_ecs::lifecycle::Add");
        assert_eq!(record.components.len(), 1);
        assert_eq!(record.components[0].name, "Health");
        assert_eq!(
            record.targets,
            ObserverTargets::Entities {
                live: 1,
                listed: alloc::vec![ObservedTarget {
                    entity: player,
                    label: "Player".into(),
                }],
            }
        );
        assert_eq!(record.summary(), "Add (Health) -> Player");
        let description = record.description();
        assert!(description.contains("Event: bevy_ecs::lifecycle::Add"));
        assert!(description.contains(&format!("Target: Player ({player})")));
    }

    #[test]
    fn an_observer_of_several_entities_lists_each_and_counts_them() {
        let mut world = World::new();
        let targets: Vec<Entity> = (0..3)
            .map(|i| world.spawn(Name::new(format!("Bell {i}"))).id())
            .collect();
        let observer = world
            .spawn(Observer::new(on_ping).with_entities(targets.iter().copied()))
            .id();
        world.flush();

        let record = record_of(&world, observer);
        assert_eq!(listed(&record), targets);
        assert_eq!(record.targets.listed()[1].label, "Bell 1");
        assert_eq!(record.summary(), "Ping -> 3 entities");
    }

    #[test]
    fn despawned_targets_are_left_out_and_reused_indices_do_not_count() {
        let mut world = World::new();
        let bells: Vec<Entity> = (0..3)
            .map(|i| world.spawn(Name::new(format!("Bell {i}"))).id())
            .collect();
        let observer = world
            .spawn(Observer::new(on_ping).with_entities(bells.iter().copied()))
            .id();
        world.flush();

        let reused = reuse_index(&mut world, bells[1]);
        assert_eq!(reused.index(), bells[1].index());
        let record = record_of(&world, observer);
        assert_eq!(listed(&record), [bells[0], bells[2]]);
        assert_eq!(record.summary(), "Ping -> 2 entities");
        assert!(!record.description().contains("Stranger"));
        let observer_component = world.get::<Observer>(observer).unwrap();
        assert!(!live_targets(&world, observer_component).any(|target| target == reused));
    }

    #[test]
    fn an_observer_whose_targets_are_all_gone_watches_no_live_entity() {
        let mut world = World::new();
        let gone = world.spawn_empty().id();
        world.despawn(gone);
        let record = ObserverReader::new(&world).record(
            Entity::PLACEHOLDER,
            &Observer::new(on_ping).with_entity(gone),
        );
        assert_eq!(record.targets.summary(), "no live entity");
        assert!(record.description().contains("Target: no live entity"));
    }

    #[test]
    fn a_thousand_targets_are_counted_but_only_a_few_are_listed() {
        let mut world = World::new();
        let targets: Vec<Entity> = (0..1000).map(|_| world.spawn_empty().id()).collect();
        let observer = world
            .spawn(Observer::new(on_ping).with_entities(targets.iter().copied()))
            .id();
        world.flush();

        let record = record_of(&world, observer);
        assert_eq!(record.targets.listed().len(), MAX_LISTED_TARGETS);
        assert_eq!(record.summary(), "Ping -> 1000 entities");
        let lines = record.description_lines();
        let target_lines: Vec<&String> = lines
            .iter()
            .filter(|(label, _)| *label == "Target")
            .map(|(_, value)| value)
            .collect();
        assert_eq!(target_lines.len(), MAX_LISTED_TARGETS + 1);
        assert_eq!(*target_lines.last().unwrap(), "and 990 more");
    }

    #[test]
    fn observers_watching_only_the_inspectors_ui_are_the_inspectors_own() {
        let mut world = World::new();
        let panel = world.spawn(InspectorUi).id();
        let button = world.spawn(ChildOf(panel)).id();
        world.entity_mut(button).observe(on_ping);
        let app_entity = world.spawn_empty().id();
        let mixed = world
            .spawn(Observer::new(on_ping).with_entities([button, app_entity]))
            .id();
        let global = world.add_observer(on_ping).id();
        world.flush();
        let own = observer_of(&world, button);

        assert_eq!(record_of(&world, own).origin, ObserverOrigin::Inspector);
        assert_ne!(record_of(&world, mixed).origin, ObserverOrigin::Inspector);
        assert_ne!(record_of(&world, global).origin, ObserverOrigin::Inspector);
    }

    #[test]
    fn the_inspector_rule_looks_at_live_targets_only() {
        let mut world = World::new();
        let panel = world.spawn(InspectorUi).id();
        let button = world.spawn(ChildOf(panel)).id();
        let other_button = world.spawn(ChildOf(panel)).id();
        let app_entity = world.spawn_empty().id();
        let app_gone = world
            .spawn(Observer::new(on_ping).with_entities([button, app_entity]))
            .id();
        let inspector_gone = world
            .spawn(Observer::new(on_ping).with_entities([other_button, app_entity]))
            .id();
        world.flush();
        assert_ne!(
            record_of(&world, app_gone).origin,
            ObserverOrigin::Inspector
        );

        world.despawn(other_button);
        assert_ne!(
            record_of(&world, inspector_gone).origin,
            ObserverOrigin::Inspector
        );
        world.despawn(app_entity);
        assert_eq!(
            record_of(&world, app_gone).origin,
            ObserverOrigin::Inspector
        );
    }

    #[test]
    fn observers_are_sorted_by_system_name_then_entity() {
        let mut world = World::new();
        let ping_a = world.add_observer(on_ping).id();
        let explode = world.add_observer(on_explode).id();
        let ping_b = world.add_observer(on_ping).id();
        world.flush();

        let order: Vec<Entity> = observer_records(&world)
            .into_iter()
            .map(|record| record.entity)
            .filter(|entity| [ping_a, explode, ping_b].contains(entity))
            .collect();
        assert_eq!(order, [explode, ping_a, ping_b]);
    }

    #[test]
    fn without_names_global_observers_of_unnamed_events_sort_last() {
        let mut world = World::new();
        let explode = world.add_observer(on_explode).id();
        let player = world.spawn(Name::new("Player")).id();
        world.entity_mut(player).observe(on_health_added);
        world.flush();
        let health = observer_of(&world, player);
        let reader = ObserverReader::new(&world).with_names(false);
        let key =
            |entity| ObserverSortKey::new(&reader, entity, world.get::<Observer>(entity).unwrap());
        assert!(key(health) < key(explode));
    }

    #[test]
    fn without_names_observers_show_their_entity_events_and_targets() {
        let mut world = World::new();
        let explode = world.add_observer(on_explode).id();
        let player = world.spawn(Name::new("Player")).id();
        world.entity_mut(player).observe(on_health_added);
        world.flush();
        let health = observer_of(&world, player);

        let record = unnamed_record_of(&world, health);
        assert_eq!(record.system, format!("Observer {health}"));
        let health_id = record.components[0].id.index();
        assert_eq!(
            record.summary(),
            format!("Add (Component {health_id}) -> Player")
        );
        assert_eq!(record.origin, ObserverOrigin::App);

        let record = unnamed_record_of(&world, explode);
        assert!(record.events[0].name.starts_with("Event "));
        assert_eq!(record.origin, ObserverOrigin::App);
    }

    #[test]
    fn systems_in_bevy_crates_are_the_engines() {
        assert!(is_engine_system("bevy_ui_widgets::button::on_press"));
        assert!(is_engine_system("bevy::prelude::thing"));
        assert!(is_engine_system(
            "<bevy_app::App as Foo>::build::{{closure}}"
        ));
        assert!(!is_engine_system("my_game::on_hit"));
        assert!(!is_engine_system("bevyish::on_hit"));
        let mut world = World::new();
        let observer = world.add_observer(on_ping).id();
        world.flush();
        assert_eq!(record_of(&world, observer).origin, ObserverOrigin::Engine);
    }

    #[test]
    fn dynamic_observers_are_the_apps() {
        let mut world = World::new();
        let observer = world
            .spawn(Observer::with_dynamic_runner(|_, _, _, _, _| {}))
            .id();
        let path = world.get::<Observer>(observer).unwrap().system_name();
        assert!(is_dynamic_runner(&path), "{}", &*path);
        assert_eq!(record_of(&world, observer).origin, ObserverOrigin::App);
    }

    #[test]
    fn closure_systems_keep_the_function_they_are_in() {
        assert_eq!(
            system_short_name("app::setup::{{closure}}"),
            "setup::{{closure}}"
        );
        assert_eq!(system_short_name("app::systems::on_hit"), "on_hit");
    }

    #[test]
    fn event_names_are_read_from_the_registered_event_component() {
        assert_eq!(
            event_type_path("bevy_ecs::event::EventWrapperComponent<app::Explode>"),
            "app::Explode"
        );
        assert_eq!(event_type_path("custom_event"), "custom_event");
    }
}
