//! The schedules of a world and the systems in them, read for the inspector and other tools to
//! show.
//!
//! [`schedule_record`] reads a [`Schedule`] into a [`ScheduleRecord`]: its systems in the order
//! the schedule runs them, each with its names, the named system sets it is in, whether it is
//! exclusive or has deferred parameters, and the tick it last ran at. It also lists the conflicts
//! of the schedule: the pairs of its systems with no ordering between them that access the same
//! data, at least one of them mutably, as the ECS records them on every build. Pairs the app
//! allows to be ambiguous are not conflicts. Reading them changes no build setting.
//! [`schedule_records`] reads every schedule in [`Schedules`], in [`schedule_order`].
//!
//! The order of a built schedule is its run order: the topological order a single-threaded
//! schedule runs its systems in, one at a time. A multi-threaded schedule may run systems with no
//! ordering between them at the same time or in another order. A schedule that has never run is not built
//! yet: its record has no systems and [`ScheduleRecord::built`] is `false`.
//!
//! The run conditions of a system and of its sets move into the built schedule when it is built,
//! and the ECS does not expose them there, so records leave them out.
//!
//! A schedule is taken out of [`Schedules`] while it runs, so a system cannot read the schedule it
//! runs in, nor [`Main`], which holds every other schedule of the main loop.
//!
//! System names come from [`DebugName`], which is only filled in with the `debug` cargo feature.
//! Without it, a system is named after its position, except sync points, which are named
//! [`ApplyDeferred`], and no system is the engine's. With names, a system is the engine's when it
//! is in the `bevy` crate or a crate whose name starts with `bevy_`. A system made of others, such
//! as a pipe, is the engine's when the first of them is.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::any::TypeId;

use bevy_app::{FixedMain, FixedMainScheduleOrder, Main, MainScheduleOrder, RunFixedMainLoop};
use bevy_ecs::{
    change_detection::{Tick, MAX_CHANGE_AGE},
    schedule::{
        graph::Direction, ApplyDeferred, InternedScheduleLabel, NodeId, Schedule, ScheduleGraph,
        ScheduleLabel, Schedules, SystemKey, SystemSet, SystemSetKey,
    },
    system::System,
    world::World,
};
use bevy_platform::collections::{HashMap, HashSet};
use bevy_utils::DebugName;

use crate::{
    archetypes::component_path,
    observers::{is_engine_system, system_short_name},
};

/// A schedule of a world, read by [`schedule_record`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduleRecord {
    /// The label of the schedule.
    pub label: InternedScheduleLabel,
    /// The name of the label, as in `Update` or `OnEnter(Menu)`.
    pub name: String,
    /// Whether the schedule has been built. One that has not lists no systems.
    pub built: bool,
    /// The systems of the schedule, in the order it runs them.
    pub systems: Vec<SystemRecord>,
    /// The conflicts between the systems of the schedule.
    pub conflicts: Vec<SystemConflict>,
}

/// A system of a schedule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemRecord {
    /// The key of the system in its schedule.
    pub key: SystemKey,
    /// The short name of the system, keeping the function a closure is in.
    pub name: String,
    /// The full name of the system.
    pub path: String,
    /// The names of the named system sets the system is in, directly or through other sets,
    /// sorted.
    pub sets: Vec<String>,
    /// The number of anonymous sets the system is in.
    pub anonymous_sets: usize,
    /// Whether the system has exclusive access to the world.
    pub exclusive: bool,
    /// Whether the system has deferred parameters, such as `Commands`.
    pub deferred: bool,
    /// Whether the system is the engine's. See the [module docs](self).
    pub engine: bool,
    /// The tick the system last ran at, see [`has_run`], or `None` for a system that keeps no
    /// last run, such as a sync point.
    pub last_run: Option<Tick>,
}

/// Two systems of a schedule with no ordering between them that access the same data, at least one
/// of them mutably.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemConflict {
    /// The index of one system in [`ScheduleRecord::systems`].
    pub first: usize,
    /// The index of the other system.
    pub second: usize,
    /// The full paths of the components and resources they conflict on. It is empty when they
    /// conflict on the whole world, because one of them is exclusive or both access every
    /// entity.
    pub data: Vec<String>,
}

impl SystemConflict {
    /// The index of the system conflicting with the system at `index`, if this conflict is one of
    /// its own.
    pub fn other(&self, index: usize) -> Option<usize> {
        if index == self.first {
            Some(self.second)
        } else if index == self.second {
            Some(self.first)
        } else {
            None
        }
    }
}

impl ScheduleRecord {
    /// The conflicts of the system at `index`.
    pub fn conflicts_of(&self, index: usize) -> impl Iterator<Item = &SystemConflict> + '_ {
        self.conflicts
            .iter()
            .filter(move |conflict| conflict.other(index).is_some())
    }
}

/// Whether a system whose last run is `last_run` has run, where `now` is the world's change tick.
///
/// A system that never ran, or did not run for longer than [`MAX_CHANGE_AGE`], reads as never run.
pub fn has_run(last_run: Tick, now: Tick) -> bool {
    now.get().wrapping_sub(last_run.get()) < MAX_CHANGE_AGE
}

/// The labels of the schedules the app runs, in the order it runs them: [`Main`], the startup
/// schedules, then the schedules of each frame, with [`FixedMain`] and the fixed schedules after
/// [`RunFixedMainLoop`], which runs them.
///
/// [`MainScheduleOrder`] is out of the world while [`Main::run_main`] runs the other schedules, so
/// read from a system of one of them, the order holds [`Main`] only.
pub fn schedule_order(world: &World) -> Vec<InternedScheduleLabel> {
    let mut order = alloc::vec![Main.intern()];
    let Some(main) = world.get_resource::<MainScheduleOrder>() else {
        return order;
    };
    order.extend(main.startup_labels.iter().copied());
    let fixed_loop = RunFixedMainLoop.intern();
    for label in &main.labels {
        order.push(*label);
        if *label == fixed_loop {
            order.push(FixedMain.intern());
            if let Some(fixed) = world.get_resource::<FixedMainScheduleOrder>() {
                order.extend(fixed.labels.iter().copied());
            }
        }
    }
    order
}

/// Reads every schedule in the [`Schedules`] of `world`: those in [`schedule_order`] in that
/// order, then the state transition schedules, those leaving a state, then those between two
/// states, then those entering one, then the rest, each group by name.
pub fn schedule_records(world: &World) -> Vec<ScheduleRecord> {
    let Some(schedules) = world.get_resource::<Schedules>() else {
        return Vec::new();
    };
    let mut records: Vec<ScheduleRecord> = schedules
        .iter()
        .map(|(_, schedule)| schedule_record(world, schedule))
        .collect();
    let order = schedule_order(world);
    records.sort_by_cached_key(|record| app_order_key(&order, record));
    records
}

fn first_path(name: &str) -> &str {
    name.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
        .find(|token| token.contains("::"))
        .unwrap_or(name)
}

pub(crate) fn app_order_key(
    order: &[InternedScheduleLabel],
    record: &ScheduleRecord,
) -> (usize, String) {
    let rank = order
        .iter()
        .position(|label| *label == record.label)
        .unwrap_or_else(|| order.len() + transition_rank(&record.name));
    (rank, record.name.clone())
}

fn transition_rank(name: &str) -> usize {
    ["OnExit(", "OnTransition", "OnEnter("]
        .iter()
        .position(|prefix| name.starts_with(prefix))
        .unwrap_or(3)
}

/// Reads `schedule` of `world`.
///
/// It reads every system of the schedule and the sets each is in, so its cost grows with the
/// number of systems and how deep their sets nest.
pub fn schedule_record(world: &World, schedule: &Schedule) -> ScheduleRecord {
    read_schedule(world, schedule, DebugName::ENABLED)
}

pub(crate) fn read_schedule(world: &World, schedule: &Schedule, names: bool) -> ScheduleRecord {
    let names = names && DebugName::ENABLED;
    let label = schedule.label();
    let mut record = ScheduleRecord {
        label,
        name: format!("{label:?}"),
        built: false,
        systems: Vec::new(),
        conflicts: Vec::new(),
    };
    let Ok(systems) = schedule.systems_with_access() else {
        return record;
    };
    record.built = true;
    let graph = schedule.graph();
    let mut sets = SetNames::default();
    for (position, (key, system)) in systems.enumerate() {
        let inner = system.system();
        let (name, path) = if names {
            let path = inner.name().to_string();
            (system_short_name(&path), path)
        } else if inner.system_type() == TypeId::of::<ApplyDeferred>() {
            ("ApplyDeferred".to_string(), "ApplyDeferred".to_string())
        } else {
            (
                format!("System {}", position + 1),
                "unknown without the debug feature".to_string(),
            )
        };
        let (named, anonymous_sets) = sets.of(graph, key, names);
        record.systems.push(SystemRecord {
            key,
            engine: names && is_engine_system(first_path(&path)),
            name,
            path,
            sets: named,
            anonymous_sets,
            exclusive: system.access().is_exclusive(),
            deferred: inner.has_deferred(),
            last_run: last_run_of(&**inner),
        });
    }
    let index: HashMap<SystemKey, usize> = record
        .systems
        .iter()
        .enumerate()
        .map(|(index, system)| (system.key, index))
        .collect();
    for (a, b, data) in graph.conflicting_systems().iter() {
        let (Some(first), Some(second)) = (index.get(a), index.get(b)) else {
            continue;
        };
        let (first, second) = (*first.min(second), *first.max(second));
        record.conflicts.push(SystemConflict {
            first,
            second,
            data: data.iter().map(|id| component_path(world, *id)).collect(),
        });
    }
    record
        .conflicts
        .sort_by_key(|conflict| (conflict.first, conflict.second));
    record
}

/// The ticks the systems of `schedule` last ran at, in the order of [`ScheduleRecord::systems`],
/// as in [`SystemRecord::last_run`].
pub fn last_runs(schedule: &Schedule) -> Vec<Option<Tick>> {
    schedule
        .systems()
        .map(|systems| systems.map(|(_, system)| last_run_of(&**system)).collect())
        .unwrap_or_default()
}

fn last_run_of(system: &dyn System<In = (), Out = ()>) -> Option<Tick> {
    (system.system_type() != TypeId::of::<ApplyDeferred>()).then(|| system.get_last_run())
}

#[derive(Default)]
struct SetNames(HashMap<SystemSetKey, Option<String>>);

impl SetNames {
    fn of(
        &mut self,
        graph: &ScheduleGraph,
        system: SystemKey,
        names: bool,
    ) -> (Vec<String>, usize) {
        let hierarchy = graph.hierarchy().graph();
        let mut seen: HashSet<SystemSetKey> = HashSet::default();
        let mut stack = alloc::vec![NodeId::System(system)];
        let mut named = Vec::new();
        let mut anonymous = 0;
        while let Some(node) = stack.pop() {
            for parent in hierarchy.neighbors_directed(node, Direction::Incoming) {
                let NodeId::Set(key) = parent else {
                    continue;
                };
                if !seen.insert(key) {
                    continue;
                }
                let Some(set) = graph.system_sets.get(key) else {
                    continue;
                };
                if set.system_type().is_some() {
                    continue;
                }
                stack.push(parent);
                let name = self
                    .0
                    .entry(key)
                    .or_insert_with(|| (!set.is_anonymous()).then(|| set_name(set, names)));
                match name {
                    Some(name) => named.push(name.clone()),
                    None => anonymous += 1,
                }
            }
        }
        named.sort();
        named.dedup();
        (named, anonymous)
    }
}

fn set_name(set: &dyn SystemSet, names: bool) -> String {
    if !names || set.debug_includes_type_name() {
        format!("{set:?}")
    } else {
        format!("{}::{set:?}", set.set_type_name().shortname())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::{App, PostUpdate, Startup, Update};
    use bevy_ecs::{
        resource::Resource,
        schedule::IntoScheduleConfigs,
        system::{Commands, IntoSystem, Res, ResMut},
    };

    #[derive(Resource, Default)]
    struct Score(u32);

    #[derive(Resource, Default)]
    struct Lives(u32);

    #[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
    enum Gameplay {
        Scoring,
    }

    #[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
    struct Hud;

    fn earn(mut score: ResMut<Score>) {
        score.0 += 1;
    }

    fn spend(mut score: ResMut<Score>) {
        score.0 = score.0.saturating_sub(1);
    }

    fn show(_: Res<Score>) {}

    fn lose(mut lives: ResMut<Lives>) {
        lives.0 = lives.0.saturating_sub(1);
    }

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Score>().init_resource::<Lives>();
        app
    }

    fn record_of(app: &App, label: impl ScheduleLabel) -> ScheduleRecord {
        let world = app.world();
        schedule_record(world, world.resource::<Schedules>().get(label).unwrap())
    }

    fn names(record: &ScheduleRecord) -> Vec<&str> {
        record
            .systems
            .iter()
            .map(|system| system.name.as_str())
            .filter(|name| *name != "ApplyDeferred")
            .collect()
    }

    fn index_of(record: &ScheduleRecord, name: &str) -> usize {
        record
            .systems
            .iter()
            .position(|system| system.name == name)
            .unwrap()
    }

    #[test]
    fn schedules_are_read_in_the_order_the_app_runs_them() {
        let mut app = app();
        app.add_systems(Startup, show)
            .add_systems(Update, show)
            .add_systems(PostUpdate, show)
            .add_systems(bevy_app::FixedUpdate, show)
            .add_systems(bevy_app::Last, show);
        app.update();
        let order: Vec<String> = schedule_records(app.world())
            .into_iter()
            .map(|record| record.name)
            .collect();
        let at = |name: &str| order.iter().position(|label| label == name).unwrap();
        assert!(at("Startup") < at("First"));
        assert!(at("RunFixedMainLoop") < at("FixedMain"));
        assert!(at("FixedMain") < at("FixedUpdate"));
        assert!(at("FixedUpdate") < at("Update"));
        assert!(at("Update") < at("PostUpdate"));
        assert!(at("PostUpdate") < at("Last"));
        assert_eq!(schedule_order(app.world())[0], Main.intern());
    }

    #[test]
    fn systems_are_listed_in_run_order() {
        let mut app = app();
        app.add_systems(Update, (show.after(spend), spend.after(earn), earn));
        app.add_systems(PostUpdate, (lose, earn, show).chain());
        app.update();
        assert_eq!(names(&record_of(&app, Update)), ["earn", "spend", "show"]);
        assert_eq!(
            names(&record_of(&app, PostUpdate)),
            ["lose", "earn", "show"]
        );
    }

    #[test]
    fn named_sets_are_listed_and_anonymous_ones_counted() {
        let mut app = app();
        app.configure_sets(Update, Gameplay::Scoring.in_set(Hud));
        app.add_systems(
            Update,
            ((earn, spend).chain().in_set(Gameplay::Scoring), show),
        );
        app.add_systems(Update, (lose, lose).run_if(|| true));
        app.update();
        let record = record_of(&app, Update);
        let earn = &record.systems[index_of(&record, "earn")];
        assert_eq!(earn.sets, ["Gameplay::Scoring", "Hud"]);
        let show = &record.systems[index_of(&record, "show")];
        assert!(show.sets.is_empty());
        let lose = &record.systems[index_of(&record, "lose")];
        assert!(lose.sets.is_empty());
        assert_eq!(lose.anonymous_sets, 1);
        assert_eq!(show.anonymous_sets, 0);
    }

    #[test]
    fn two_unordered_writers_of_a_resource_conflict_on_it() {
        let mut app = app();
        app.add_systems(Update, (earn, spend, lose));
        app.update();
        let record = record_of(&app, Update);
        let (earn, spend) = (index_of(&record, "earn"), index_of(&record, "spend"));
        assert_eq!(record.conflicts.len(), 1);
        let conflict = &record.conflicts[0];
        assert_eq!(conflict.other(earn), Some(spend));
        assert_eq!(conflict.other(spend), Some(earn));
        assert_eq!(record.conflicts_of(earn).count(), 1);
        assert_eq!(record.conflicts_of(spend).count(), 1);
        assert_eq!(record.conflicts_of(index_of(&record, "lose")).count(), 0);
        assert_eq!(conflict.data.len(), 1);
        assert!(conflict.data[0].ends_with("schedules::tests::Score"));
        let settings = app
            .world()
            .resource::<Schedules>()
            .get(Update)
            .unwrap()
            .get_build_settings();
        assert_eq!(
            settings.ambiguity_detection,
            bevy_ecs::schedule::LogLevel::Ignore
        );
    }

    #[test]
    fn ordering_the_writers_or_allowing_the_ambiguity_removes_the_conflict() {
        let mut app = app();
        app.add_systems(Update, (earn, spend.after(earn)));
        app.add_systems(PostUpdate, (earn, spend.ambiguous_with(earn)));
        app.update();
        assert!(record_of(&app, Update).conflicts.is_empty());
        assert!(record_of(&app, PostUpdate).conflicts.is_empty());
    }

    #[test]
    fn exclusive_systems_conflict_on_the_whole_world() {
        let mut app = app();
        app.add_systems(Update, (|_: &mut World| {}, show));
        app.update();
        let record = record_of(&app, Update);
        assert_eq!(record.conflicts.len(), 1);
        assert!(record.conflicts[0].data.is_empty());
        let exclusive: Vec<bool> = record.systems.iter().map(|s| s.exclusive).collect();
        assert_eq!(exclusive.iter().filter(|exclusive| **exclusive).count(), 1);
        assert!(!record.systems[index_of(&record, "show")].exclusive);
    }

    #[test]
    fn systems_with_commands_have_deferred_parameters() {
        let mut app = app();
        app.add_systems(
            Update,
            (
                |mut commands: Commands| {
                    commands.spawn_empty();
                },
                show,
            ),
        );
        app.update();
        let record = record_of(&app, Update);
        assert!(!record.systems[index_of(&record, "show")].deferred);
        assert!(record.systems.iter().any(|system| system.deferred));
    }

    #[test]
    fn systems_of_bevy_crates_are_the_engines() {
        let mut app = app();
        let named = IntoSystem::into_system(show).with_name("my_game::hud::show_score");
        app.add_systems(Update, (named, earn));
        app.update();
        let record = record_of(&app, Update);
        let app_system = &record.systems[index_of(&record, "show_score")];
        assert!(!app_system.engine);
        assert_eq!(app_system.path, "my_game::hud::show_score");
        assert!(record.systems[index_of(&record, "earn")].engine);
        assert_eq!(first_path("Pipe(my_game::a, bevy_app::b)"), "my_game::a");
        assert_eq!(
            first_path("<bevy_app::App as Foo>::build::{{closure}}"),
            "bevy_app::App"
        );
    }

    #[test]
    fn without_names_systems_are_numbered_and_none_is_the_engines() {
        let mut app = app();
        app.add_systems(
            Update,
            (
                |mut commands: Commands| {
                    commands.spawn_empty();
                },
                show,
            )
                .chain(),
        );
        app.update();
        let world = app.world();
        let schedule = world.resource::<Schedules>().get(Update).unwrap();
        let record = read_schedule(world, schedule, false);
        let names: Vec<&str> = record.systems.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["System 1", "ApplyDeferred", "System 3"]);
        assert!(record.systems.iter().all(|system| !system.engine));
        assert_eq!(record.systems[0].path, "unknown without the debug feature");
        assert_eq!(record.name, "Update");
    }

    #[test]
    fn a_schedule_that_never_ran_is_not_built() {
        #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
        struct Later;
        let mut app = app();
        app.add_systems(Later, show);
        let record = record_of(&app, Later);
        assert!(!record.built);
        assert!(record.systems.is_empty());
    }

    #[test]
    fn last_runs_follow_the_systems_and_tell_systems_that_never_ran() {
        let mut app = app();
        app.add_systems(Update, (earn, show.run_if(|| false)));
        app.update();
        let world = app.world();
        let schedule = world.resource::<Schedules>().get(Update).unwrap();
        let record = schedule_record(world, schedule);
        let ticks = last_runs(schedule);
        assert_eq!(ticks.len(), record.systems.len());
        let now = world.read_change_tick();
        assert!(has_run(ticks[index_of(&record, "earn")].unwrap(), now));
        assert!(!has_run(ticks[index_of(&record, "show")].unwrap(), now));
    }

    #[test]
    fn sync_points_keep_no_last_run_with_or_without_names() {
        let mut app = app();
        app.add_systems(
            Update,
            (
                |mut commands: Commands| {
                    commands.spawn_empty();
                },
                show,
            )
                .chain(),
        );
        app.update();
        let world = app.world();
        let schedule = world.resource::<Schedules>().get(Update).unwrap();
        for names in [true, false] {
            let record = read_schedule(world, schedule, names);
            let expected = if names {
                "apply_deferred"
            } else {
                "ApplyDeferred"
            };
            assert_eq!(record.systems[1].name, expected);
            assert_eq!(record.systems[1].last_run, None);
            assert!(record.systems[0].last_run.is_some());
        }
        assert_eq!(last_runs(schedule)[1], None);
    }

    #[test]
    fn state_transition_schedules_sort_together_after_the_main_order() {
        #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
        struct OnEnter(u8);
        #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
        struct OnExit(u8);
        #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
        struct Aaa;
        let mut app = app();
        app.add_systems(OnEnter(1), show)
            .add_systems(Aaa, show)
            .add_systems(OnExit(1), show)
            .add_systems(OnEnter(0), show)
            .add_systems(Update, show);
        app.update();
        let order: Vec<String> = schedule_records(app.world())
            .into_iter()
            .map(|record| record.name)
            .collect();
        let tail: Vec<&str> = order
            .iter()
            .map(String::as_str)
            .skip_while(|name| *name != "OnExit(1)")
            .collect();
        assert_eq!(tail[..4], ["OnExit(1)", "OnEnter(0)", "OnEnter(1)", "Aaa"]);
        let at = |name: &str| order.iter().position(|shown| shown == name).unwrap();
        assert!(at("Last") < at("OnExit(1)"));
    }
}
