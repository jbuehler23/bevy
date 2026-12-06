use alloc::{borrow::Cow, string::String, vec, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bevy_app::App;
use bevy_ecs::{error::FallbackErrorHandler, prelude::*, system::RegisteredSystemError};

use crate::{prelude::*, ArgumentProblem, OperationError, OperationInfo, OperationRan, Operations};

#[derive(Resource, Default)]
struct Log(Vec<String>);

#[derive(Resource)]
struct Enabled(bool);

#[derive(Component)]
struct Marker;

struct Greet;

impl Operation for Greet {
    const ID: &'static str = "test.greet";
    const LABEL: &'static str = "Greet";
    const DESCRIPTION: &'static str = "Adds a greeting to the log";
    const PARAMETERS: &'static [OperationParam] = &[
        OperationParam::new("name", OperationValueKind::String, "Who to greet"),
        OperationParam::new("volume", OperationValueKind::Float, ""),
    ];

    fn run() -> impl OperationSystem {
        operation_system(|In(args): In<OperationArgs>, mut log: ResMut<Log>| {
            let name = args.get_str("name").unwrap_or("world");
            log.0.push(alloc::format!("hello {name}"));
            OperationResult::Finished
        })
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|_: In<OperationArgs>, enabled: Res<Enabled>| enabled.0)
    }
}

struct Decline;

impl Operation for Decline {
    const ID: &'static str = "test.decline";
    const LABEL: &'static str = "Decline";

    fn run() -> impl OperationSystem {
        operation_system(|In(_): In<OperationArgs>| OperationResult::Canceled)
    }
}

struct GreetLoudly;

impl Operation for GreetLoudly {
    const ID: &'static str = Greet::ID;
    const LABEL: &'static str = "Greet Loudly";

    fn run() -> impl OperationSystem {
        operation_system(|In(_): In<OperationArgs>, mut log: ResMut<Log>| {
            log.0.push("HELLO".into());
            OperationResult::Finished
        })
    }
}

struct Scale;

impl Operation for Scale {
    const ID: &'static str = "test.scale";
    const LABEL: &'static str = "Scale";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new("factor", OperationValueKind::Float, "").required()];

    fn run() -> impl OperationSystem {
        operation_system(|In(args): In<OperationArgs>, mut log: ResMut<Log>| {
            log.0.push(alloc::format!("{:?}", args.get_f64("factor")));
            OperationResult::Finished
        })
    }
}

/// Available only when its `limit` argument is at least the [`Ceiling`].
struct UpTo;

#[derive(Resource)]
struct Ceiling(i64);

impl Operation for UpTo {
    const ID: &'static str = "test.up_to";
    const LABEL: &'static str = "Up To";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new("limit", OperationValueKind::Int, "").required()];

    fn run() -> impl OperationSystem {
        operation_system(|In(args): In<OperationArgs>, mut log: ResMut<Log>| {
            log.0
                .push(alloc::format!("up to {:?}", args.get_i64("limit")));
            OperationResult::Finished
        })
    }

    fn availability() -> impl AvailabilitySystem {
        availability_system(|In(args): In<OperationArgs>, ceiling: Res<Ceiling>| {
            args.get_i64("limit")
                .is_some_and(|limit| limit >= ceiling.0)
        })
    }
}

struct NeedsMarker;

impl Operation for NeedsMarker {
    const ID: &'static str = "test.needs_marker";
    const LABEL: &'static str = "Needs Marker";

    fn run() -> impl OperationSystem {
        operation_system(|In(_): In<OperationArgs>, _marker: Single<&Marker>| {
            OperationResult::Finished
        })
    }
}

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins(OperationsPlugin)
        .init_resource::<Log>()
        .insert_resource(Enabled(true))
        .register_operation::<Greet>()
        .register_operation::<Decline>();
    app
}

fn log(app: &App) -> &[String] {
    &app.world().resource::<Log>().0
}

fn count_failures(app: &mut App) -> &'static AtomicBool {
    static FAILED: AtomicBool = AtomicBool::new(false);
    app.insert_resource(FallbackErrorHandler(|_, _| {
        FAILED.store(true, Ordering::Relaxed);
    }));
    &FAILED
}

#[test]
fn registers_before_plugin_is_added() {
    let mut app = App::new();
    app.register_operation::<Decline>()
        .add_plugins(OperationsPlugin);
    assert!(app.world().resource::<Operations>().contains(Decline::ID));
    assert_eq!(
        app.world_mut().run_operation::<Decline>().unwrap(),
        OperationResult::Canceled
    );
}

#[test]
fn registers_after_plugin_is_added() {
    let mut app = App::new();
    app.add_plugins(OperationsPlugin)
        .register_operation::<Decline>();
    assert!(app.world().resource::<Operations>().contains(Decline::ID));
}

#[test]
fn lists_operations_in_registration_order() {
    let app = test_app();
    let operations = app.world().resource::<Operations>();
    let ids: Vec<_> = operations.iter().map(OperationInfo::id).collect();
    assert_eq!(ids, [Greet::ID, Decline::ID]);
    let greet = operations.get(Greet::ID).unwrap();
    assert_eq!(greet.label(), "Greet");
    assert_eq!(greet.description(), "Adds a greeting to the log");
    assert_eq!(greet.parameters()[0].name(), "name");
    assert_eq!(greet.parameters()[0].kind(), OperationValueKind::String);
    assert_eq!(greet.parameters()[0].description(), "Who to greet");
    assert!(!greet.parameters()[0].is_required());
}

#[test]
fn the_undo_declaration_is_read_from_the_registry_by_id() {
    struct Pan;

    impl Operation for Pan {
        const ID: &'static str = "test.pan";
        const LABEL: &'static str = "Pan";
        const UNDO: OperationUndo = OperationUndo::Skipped;

        fn run() -> impl OperationSystem {
            operation_system(|In(_): In<OperationArgs>| OperationResult::Finished)
        }
    }

    let mut app = test_app();
    app.register_operation::<Pan>()
        .register_operation_with(OperationRegistration::new(
            OperationInfo::new("test.zoom", "Zoom").with_undo(OperationUndo::Skipped),
            |In(_): In<OperationArgs>| OperationResult::Finished,
        ));
    let operations = app.world().resource::<Operations>();
    let undo = |id| operations.get(id).unwrap().undo();
    assert_eq!(undo(Greet::ID), OperationUndo::Recorded);
    assert_eq!(undo(Pan::ID), OperationUndo::Skipped);
    assert_eq!(undo("test.zoom"), OperationUndo::Skipped);
}

#[test]
fn runs_by_type_and_by_id() {
    let mut app = test_app();
    app.world_mut().run_operation::<Greet>().unwrap();
    app.world_mut().run_operation_by_id(Greet::ID).unwrap();
    assert_eq!(log(&app), ["hello world", "hello world"]);
}

#[test]
fn passes_args_to_run_system() {
    let mut app = test_app();
    let args = OperationArgs::new().with("name", "bevy");
    app.world_mut()
        .run_operation_with::<Greet>(args.clone())
        .unwrap();
    app.world_mut()
        .run_operation_by_id_with(Greet::ID, args)
        .unwrap();
    assert_eq!(log(&app), ["hello bevy", "hello bevy"]);
}

#[test]
fn returns_run_system_result() {
    let mut app = test_app();
    let world = app.world_mut();
    assert_eq!(
        world.run_operation::<Greet>().unwrap(),
        OperationResult::Finished
    );
    assert_eq!(
        world.run_operation::<Decline>().unwrap(),
        OperationResult::Canceled
    );
}

#[test]
fn unavailable_operation_does_not_run() {
    let mut app = test_app();
    app.insert_resource(Enabled(false));
    let world = app.world_mut();
    assert!(!world.is_operation_available(Greet::ID).unwrap());
    assert!(matches!(
        world.run_operation::<Greet>(),
        Err(OperationError::Unavailable(id)) if id == Greet::ID
    ));
    assert!(log(&app).is_empty());
}

#[test]
fn skipped_availability_means_unavailable() {
    let mut app = test_app();
    app.register_operation_with(
        OperationRegistration::new(
            OperationInfo::new("test.marked", "Marked"),
            |In(_): In<OperationArgs>| OperationResult::Finished,
        )
        .with_availability(|_: In<OperationArgs>, _marker: Single<&Marker>| true),
    );
    let world = app.world_mut();
    assert!(!world.is_operation_available("test.marked").unwrap());
    world.spawn(Marker);
    assert!(world.is_operation_available("test.marked").unwrap());
}

#[test]
fn failed_availability_reports_an_error() {
    let mut app = test_app();
    app.world_mut().remove_resource::<Enabled>();
    assert!(matches!(
        app.world_mut().run_operation::<Greet>(),
        Err(OperationError::Availability { id, .. }) if id == Greet::ID
    ));
    assert!(log(&app).is_empty());
}

#[test]
fn unknown_id_is_an_error() {
    let mut app = test_app();
    let world = app.world_mut();
    assert!(matches!(
        world.run_operation_by_id("test.missing"),
        Err(OperationError::Unknown(id)) if id == "test.missing"
    ));
    assert!(matches!(
        world.is_operation_available("test.missing"),
        Err(OperationError::Unknown(_))
    ));
}

#[test]
fn undeclared_argument_is_rejected() {
    let mut app = test_app();
    let result = app
        .world_mut()
        .run_operation_with::<Greet>(OperationArgs::new().with("shout", true));
    assert!(matches!(
        result,
        Err(OperationError::Argument { name, problem: ArgumentProblem::Undeclared, .. }) if name == "shout"
    ));
    assert!(log(&app).is_empty());
}

#[test]
fn argument_of_wrong_kind_is_rejected() {
    let mut app = test_app();
    let result = app
        .world_mut()
        .run_operation_with::<Greet>(OperationArgs::new().with("name", 3));
    assert!(matches!(
        result,
        Err(OperationError::Argument {
            problem: ArgumentProblem::WrongKind {
                expected: OperationValueKind::String,
                found: OperationValueKind::Int
            },
            ..
        })
    ));
    assert!(log(&app).is_empty());
}

#[test]
fn int_argument_is_accepted_as_float() {
    let mut app = test_app();
    app.register_operation::<Scale>();
    app.world_mut()
        .run_operation_with::<Scale>(OperationArgs::new().with("factor", 2))
        .unwrap();
    assert_eq!(log(&app), ["Some(2.0)"]);
}

#[test]
fn missing_required_argument_is_rejected() {
    let mut app = test_app();
    app.register_operation::<Scale>();
    assert!(matches!(
        app.world_mut().run_operation::<Scale>(),
        Err(OperationError::Argument { name, problem: ArgumentProblem::Missing, .. }) if name == "factor"
    ));
    assert!(log(&app).is_empty());
}

#[test]
fn reregistering_replaces_entry_and_unregisters_old_systems() {
    let mut app = test_app();
    let operations = app.world().resource::<Operations>();
    let old = operations.entry(Greet::ID).unwrap();
    let (old_run, old_available) = (old.run, old.available.unwrap());

    app.register_operation::<GreetLoudly>();

    let operations = app.world().resource::<Operations>();
    assert_eq!(operations.len(), 2);
    assert_eq!(operations.iter().next().unwrap().label(), "Greet Loudly");

    let world = app.world_mut();
    assert!(matches!(
        world.run_system_with(old_run, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));
    assert!(matches!(
        world.run_system_with(old_available, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));

    world.run_operation_by_id(Greet::ID).unwrap();
    assert_eq!(log(&app), ["HELLO"]);
}

#[test]
fn runtime_operation_with_owned_id_runs_and_unregisters() {
    let mut app = test_app();
    let id = String::from("runtime.add");
    let info = OperationInfo::new(id.clone(), String::from("Add"))
        .with_description(String::from("Adds to the log"))
        .with_parameters(vec![OperationParam::owned(
            String::from("text"),
            OperationValueKind::String,
            "",
        )
        .required()]);
    app.register_operation_with(OperationRegistration::new(
        info,
        |In(args): In<OperationArgs>, mut log: ResMut<Log>| {
            log.0.push(args.get_str("text").unwrap().into());
            OperationResult::Finished
        },
    ));

    let world = app.world_mut();
    let run = world
        .resource::<Operations>()
        .entry(&id)
        .map(|entry| entry.run)
        .unwrap();
    world
        .run_operation_by_id_with(&id, OperationArgs::new().with("text", "runtime"))
        .unwrap();

    assert!(world.unregister_operation(&id));
    assert!(!world.unregister_operation(&id));
    assert!(!world.resource::<Operations>().contains(&id));
    assert!(matches!(
        world.run_system_with(run, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));
    assert!(matches!(
        world.run_operation_by_id(&id),
        Err(OperationError::Unknown(_))
    ));
    assert_eq!(log(&app), ["runtime"]);
}

#[test]
fn unregistering_keeps_order_of_the_rest() {
    let mut app = test_app();
    app.register_operation::<Scale>();
    assert!(app.world_mut().unregister_operation(Greet::ID));
    let operations = app.world().resource::<Operations>();
    let ids: Vec<_> = operations.iter().map(OperationInfo::id).collect();
    assert_eq!(ids, [Decline::ID, Scale::ID]);
    assert_eq!(operations.get(Scale::ID).unwrap().label(), "Scale");
}

#[test]
fn operation_runs_other_operations_directly_and_through_commands() {
    let mut app = test_app();
    app.register_operation_with(OperationRegistration::new(
        OperationInfo::new("test.both", "Both"),
        |In(_): In<OperationArgs>, world: &mut World| {
            world.run_operation::<Greet>().unwrap();
            world
                .commands()
                .run_operation_with::<Greet>(OperationArgs::new().with("name", "later"));
            world.resource_mut::<Log>().0.push("both".into());
            OperationResult::Finished
        },
    ));
    app.world_mut().run_operation_by_id("test.both").unwrap();
    assert_eq!(log(&app), ["hello world", "both", "hello later"]);
}

#[test]
fn operation_running_itself_directly_gets_an_error() {
    #[derive(Resource)]
    struct Nested(bool);

    let mut app = test_app();
    app.register_operation_with(OperationRegistration::new(
        OperationInfo::new("test.again", "Again"),
        |In(_): In<OperationArgs>, world: &mut World| {
            let nested = world.run_operation_by_id("test.again");
            world.insert_resource(Nested(matches!(nested, Err(OperationError::Run { .. }))));
            OperationResult::Finished
        },
    ));
    app.world_mut().run_operation_by_id("test.again").unwrap();
    assert!(app.world().resource::<Nested>().0);
}

#[test]
fn operation_can_unregister_itself_while_running() {
    let mut app = test_app();
    app.register_operation_with(OperationRegistration::new(
        OperationInfo::new("test.once", "Once"),
        |In(_): In<OperationArgs>, world: &mut World| {
            assert!(world.unregister_operation("test.once"));
            OperationResult::Finished
        },
    ));
    let world = app.world_mut();
    let run = world
        .resource::<Operations>()
        .entry("test.once")
        .unwrap()
        .run;
    assert_eq!(
        world.run_operation_by_id("test.once").unwrap(),
        OperationResult::Finished
    );
    assert!(!world.resource::<Operations>().contains("test.once"));
    assert!(matches!(
        world.run_system_with(run, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));
}

#[test]
fn operation_can_replace_itself_while_running() {
    let mut app = test_app();
    app.register_operation_with(OperationRegistration::new(
        OperationInfo::new(Greet::ID, "Replace"),
        |In(_): In<OperationArgs>, world: &mut World| {
            world.register_operation::<GreetLoudly>();
            OperationResult::Finished
        },
    ));
    let world = app.world_mut();
    world.run_operation_by_id(Greet::ID).unwrap();
    world.run_operation_by_id(Greet::ID).unwrap();
    assert_eq!(log(&app), ["HELLO"]);
}

#[test]
fn skipped_run_system_is_reported_from_world() {
    let mut app = test_app();
    app.register_operation::<NeedsMarker>();
    assert!(matches!(
        app.world_mut().run_operation::<NeedsMarker>(),
        Err(OperationError::Skipped { id, .. }) if id == NeedsMarker::ID
    ));
}

#[test]
fn ran_event_reports_id_and_result() {
    #[derive(Resource, Default)]
    struct Ran(Vec<OperationRan>);

    let mut app = test_app();
    app.init_resource::<Ran>()
        .add_observer(|ran: On<OperationRan>, mut seen: ResMut<Ran>| seen.0.push(ran.clone()));

    app.world_mut().run_operation::<Greet>().unwrap();
    app.world_mut().run_operation::<Decline>().unwrap();
    app.insert_resource(Enabled(false));
    app.world_mut().run_operation::<Greet>().ok();

    assert_eq!(
        app.world().resource::<Ran>().0,
        vec![
            OperationRan {
                id: Cow::Borrowed(Greet::ID),
                result: OperationResult::Finished
            },
            OperationRan {
                id: Cow::Borrowed(Decline::ID),
                result: OperationResult::Canceled
            },
        ]
    );
}

#[test]
fn ran_event_sees_commands_of_the_operation() {
    #[derive(Resource, Default)]
    struct MarkersSeen(usize);

    let mut app = test_app();
    app.init_resource::<MarkersSeen>()
        .register_operation_with(OperationRegistration::new(
            OperationInfo::new("test.spawn", "Spawn"),
            |In(_): In<OperationArgs>, mut commands: Commands| {
                commands.spawn(Marker);
                OperationResult::Finished
            },
        ))
        .add_observer(
            |_ran: On<OperationRan>, markers: Query<&Marker>, mut seen: ResMut<MarkersSeen>| {
                seen.0 = markers.iter().count();
            },
        );
    app.world_mut().run_operation_by_id("test.spawn").unwrap();
    assert_eq!(app.world().resource::<MarkersSeen>().0, 1);
}

#[test]
fn commands_run_operations_by_type_and_by_id() {
    let mut app = test_app();
    let world = app.world_mut();
    let mut commands = world.commands();
    commands.run_operation::<Greet>();
    commands.run_operation_with::<Greet>(OperationArgs::new().with("name", "a"));
    commands.run_operation_by_id(Greet::ID);
    commands.run_operation_by_id_with(Greet::ID, OperationArgs::new().with("name", "b"));
    world.flush();
    assert_eq!(
        log(&app),
        ["hello world", "hello a", "hello world", "hello b"]
    );
}

#[test]
fn commands_skip_unavailable_operation_without_error() {
    let mut app = test_app();
    let failed = count_failures(&mut app);
    app.insert_resource(Enabled(false));
    let world = app.world_mut();
    world.commands().run_operation::<Greet>();
    world.flush();
    assert!(log(&app).is_empty());
    assert!(!failed.load(Ordering::Relaxed));
}

#[test]
fn commands_warn_on_skipped_run_without_error() {
    let mut app = test_app();
    let failed = count_failures(&mut app);
    app.register_operation::<NeedsMarker>();
    let world = app.world_mut();
    world.commands().run_operation::<NeedsMarker>();
    world.flush();
    assert!(!failed.load(Ordering::Relaxed));
}

#[test]
fn commands_do_not_send_unknown_id_to_error_handler() {
    static FAILED: AtomicBool = AtomicBool::new(false);

    let mut app = test_app();
    app.insert_resource(FallbackErrorHandler(|_, _| {
        FAILED.store(true, Ordering::Relaxed);
    }));
    let world = app.world_mut();
    world.commands().run_operation_by_id("test.missing");
    world.flush();
    assert!(!FAILED.load(Ordering::Relaxed));
}

#[test]
fn args_keep_order_and_replace_in_place() {
    let mut args = OperationArgs::new().with("a", 1).with("b", true);
    args.set("a", 2.5);
    let entries: Vec<_> = args
        .iter()
        .map(|(name, value)| (name, value.clone()))
        .collect();
    assert_eq!(
        entries,
        [
            ("a", crate::OperationValue::Float(2.5)),
            ("b", crate::OperationValue::Bool(true))
        ]
    );
    assert_eq!(args.get_i64("a"), None);
    assert_eq!(args.get_f64("a"), Some(2.5));
    assert_eq!(args.get("missing"), None);
}

#[test]
fn availability_receives_the_arguments_of_the_run() {
    let mut app = test_app();
    app.insert_resource(Ceiling(5)).register_operation::<UpTo>();
    let world = app.world_mut();

    assert!(world
        .is_operation_available_with(UpTo::ID, OperationArgs::new().with("limit", 7))
        .unwrap());
    assert!(!world
        .is_operation_available_with(UpTo::ID, OperationArgs::new().with("limit", 2))
        .unwrap());
    assert!(matches!(
        world.run_operation_with::<UpTo>(OperationArgs::new().with("limit", 2)),
        Err(OperationError::Unavailable(_))
    ));
    world
        .run_operation_with::<UpTo>(OperationArgs::new().with("limit", 7))
        .unwrap();
    assert_eq!(log(&app), ["up to Some(7)"]);
}

#[test]
fn availability_with_rejected_arguments_is_an_error() {
    let mut app = test_app();
    app.insert_resource(Ceiling(5)).register_operation::<UpTo>();

    assert!(matches!(
        app.world_mut().is_operation_available(UpTo::ID),
        Err(OperationError::Argument { .. })
    ));
}

/// Like [`UpTo`], and says by how much the `limit` argument falls short.
struct UpToWithReason;

#[derive(Resource, Default)]
struct ReasonsAsked(AtomicUsize);

impl Operation for UpToWithReason {
    const ID: &'static str = "test.up_to_with_reason";
    const LABEL: &'static str = "Up To";
    const DESCRIPTION: &'static str = "Runs up to a limit";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new("limit", OperationValueKind::Int, "").required()];

    fn run() -> impl OperationSystem {
        UpTo::run()
    }

    fn availability() -> impl AvailabilitySystem {
        UpTo::availability()
    }

    fn unavailable_reason() -> impl ReasonSystem {
        reason_system(
            |In(args): In<OperationArgs>, ceiling: Res<Ceiling>, asked: Res<ReasonsAsked>| {
                asked.0.fetch_add(1, Ordering::Relaxed);
                let limit = args.get_i64("limit")?;
                Some(alloc::format!("{} short", ceiling.0 - limit))
            },
        )
    }
}

fn reason_app() -> App {
    let mut app = test_app();
    app.insert_resource(Ceiling(5))
        .init_resource::<ReasonsAsked>()
        .register_operation::<UpToWithReason>();
    app
}

fn reasons_asked(app: &App) -> usize {
    app.world()
        .resource::<ReasonsAsked>()
        .0
        .load(Ordering::Relaxed)
}

fn reason(app: &mut App, limit: i64) -> Option<String> {
    app.world_mut()
        .operation_unavailable_reason(
            UpToWithReason::ID,
            OperationArgs::new().with("limit", limit),
        )
        .unwrap()
}

#[test]
fn reason_is_given_only_while_unavailable_and_receives_the_arguments() {
    let mut app = reason_app();
    assert_eq!(reason(&mut app, 2).as_deref(), Some("3 short"));
    assert_eq!(reason(&mut app, 4).as_deref(), Some("1 short"));
    assert_eq!(reasons_asked(&app), 2);
    assert_eq!(reason(&mut app, 5), None);
    assert_eq!(reason(&mut app, 9), None);
    assert_eq!(reasons_asked(&app), 2);
}

#[test]
fn operation_without_a_reason_gives_none_while_unavailable() {
    let mut app = test_app();
    app.insert_resource(Enabled(false));
    assert_eq!(
        app.world_mut()
            .operation_unavailable_reason(Greet::ID, OperationArgs::new())
            .unwrap(),
        None
    );
}

#[test]
fn reason_with_rejected_arguments_or_unknown_id_is_an_error() {
    let mut app = reason_app();
    let world = app.world_mut();
    assert!(matches!(
        world.operation_unavailable_reason(UpToWithReason::ID, OperationArgs::new()),
        Err(OperationError::Argument { .. })
    ));
    assert!(matches!(
        world.operation_unavailable_reason("test.missing", OperationArgs::new()),
        Err(OperationError::Unknown(_))
    ));
}

#[test]
fn reason_system_is_freed_on_replace_and_unregister() {
    let mut app = reason_app();
    let reason_of = |app: &App| {
        app.world()
            .resource::<Operations>()
            .entry(UpToWithReason::ID)
            .and_then(|entry| entry.reason)
            .unwrap()
    };
    let first = reason_of(&app);
    app.register_operation::<UpToWithReason>();
    let second = reason_of(&app);
    assert_ne!(first, second);
    assert!(matches!(
        app.world_mut().run_system_with(first, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));

    assert!(app.world_mut().unregister_operation(UpToWithReason::ID));
    assert!(matches!(
        app.world_mut()
            .run_system_with(second, OperationArgs::new()),
        Err(RegisteredSystemError::SystemIdNotRegistered(_))
    ));
}

#[test]
fn runtime_operation_with_a_reason_gives_it_while_unavailable() {
    let mut app = test_app();
    app.register_operation_with(
        OperationRegistration::new(
            OperationInfo::new("runtime.gated", "Gated"),
            |In(_): In<OperationArgs>| OperationResult::Finished,
        )
        .with_availability(|_: In<OperationArgs>, enabled: Res<Enabled>| enabled.0)
        .with_reason(|_: In<OperationArgs>| Some(String::from("Switched off"))),
    );
    let world = app.world_mut();
    assert_eq!(
        world
            .operation_unavailable_reason("runtime.gated", OperationArgs::new())
            .unwrap(),
        None
    );
    world.insert_resource(Enabled(false));
    assert_eq!(
        world
            .operation_unavailable_reason("runtime.gated", OperationArgs::new())
            .unwrap()
            .as_deref(),
        Some("Switched off")
    );
    assert!(world.unregister_operation("runtime.gated"));
}

#[cfg(feature = "ui")]
mod ui {
    use bevy_ui::InteractionDisabled;
    use bevy_ui_widgets::{Activate, MenuItemCheckbox, ValueChange};

    use super::*;

    #[test]
    fn activating_bound_widget_runs_operation_with_args() {
        let mut app = test_app();
        let binding =
            RunOperation::new::<Greet>().with_args(OperationArgs::new().with("name", "button"));
        let widget = app.world_mut().spawn(binding).id();
        let other = app.world_mut().spawn_empty().id();

        app.world_mut().trigger(Activate { entity: widget });
        app.world_mut().trigger(Activate { entity: other });
        app.world_mut().flush();

        assert_eq!(log(&app), ["hello button"]);
    }

    #[test]
    fn toggling_a_bound_checkbox_menu_item_runs_the_operation_either_way() {
        let mut app = test_app();
        let binding =
            RunOperation::new::<Greet>().with_args(OperationArgs::new().with("name", "item"));
        let item = app
            .world_mut()
            .spawn((MenuItemCheckbox, binding.clone()))
            .id();
        let plain = app.world_mut().spawn(binding).id();

        for (source, value) in [(item, true), (item, false), (plain, true)] {
            app.world_mut().trigger(ValueChange {
                source,
                value,
                is_final: true,
            });
        }
        app.world_mut().flush();

        assert_eq!(log(&app), ["hello item", "hello item"]);
    }

    #[test]
    fn activating_widget_with_skipped_run_does_not_reach_error_handler() {
        let mut app = test_app();
        let failed = count_failures(&mut app);
        app.register_operation::<NeedsMarker>();
        let widget = app
            .world_mut()
            .spawn(RunOperation::new::<NeedsMarker>())
            .id();
        app.world_mut().trigger(Activate { entity: widget });
        app.world_mut().flush();
        assert!(!failed.load(Ordering::Relaxed));
    }

    #[test]
    fn widget_is_disabled_while_operation_is_unavailable() {
        let mut app = test_app();
        let widget = app.world_mut().spawn(RunOperation::by_id(Greet::ID)).id();

        app.update();
        assert!(!app.world().entity(widget).contains::<InteractionDisabled>());

        app.insert_resource(Enabled(false));
        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());

        app.insert_resource(Enabled(true));
        app.update();
        assert!(!app.world().entity(widget).contains::<InteractionDisabled>());
    }

    #[test]
    fn widgets_bound_to_one_operation_with_different_args_get_their_own_disabled_state() {
        let mut app = test_app();
        app.insert_resource(Ceiling(5)).register_operation::<UpTo>();
        let bind = |limit: i64| {
            RunOperation::new::<UpTo>().with_args(OperationArgs::new().with("limit", limit))
        };
        let low = app.world_mut().spawn(bind(2)).id();
        let high = app.world_mut().spawn(bind(7)).id();
        let high_again = app.world_mut().spawn(bind(7)).id();

        app.update();
        assert!(app.world().entity(low).contains::<InteractionDisabled>());
        assert!(!app.world().entity(high).contains::<InteractionDisabled>());
        assert!(!app
            .world()
            .entity(high_again)
            .contains::<InteractionDisabled>());

        app.insert_resource(Ceiling(1));
        app.update();
        assert!(!app.world().entity(low).contains::<InteractionDisabled>());
        assert!(!app.world().entity(high).contains::<InteractionDisabled>());

        app.insert_resource(Ceiling(10));
        app.update();
        for widget in [low, high, high_again] {
            assert!(app.world().entity(widget).contains::<InteractionDisabled>());
        }
    }

    #[test]
    fn widget_with_rejected_args_is_disabled() {
        let mut app = test_app();
        let widget = app
            .world_mut()
            .spawn(RunOperation::new::<Greet>().with_args(OperationArgs::new().with("unknown", 1)))
            .id();
        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());
    }

    #[test]
    fn widget_bound_to_an_unavailable_operation_is_disabled_before_the_next_update() {
        let mut app = test_app();
        let world = app.world_mut();
        let widget = world.spawn(RunOperation::by_id("test.missing")).id();
        world.flush();
        assert!(world.entity(widget).contains::<InteractionDisabled>());
    }

    #[test]
    fn widget_bound_to_unknown_id_is_disabled() {
        let mut app = test_app();
        let widget = app
            .world_mut()
            .spawn(RunOperation::by_id("test.missing"))
            .id();
        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());
    }

    #[test]
    fn existing_interaction_disabled_is_left_alone() {
        let mut app = test_app();
        let widget = app
            .world_mut()
            .spawn((RunOperation::new::<Greet>(), InteractionDisabled))
            .id();

        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());

        app.insert_resource(Enabled(false));
        app.update();
        app.insert_resource(Enabled(true));
        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());
    }

    #[test]
    fn removing_binding_clears_the_disabled_state_it_added() {
        let mut app = test_app();
        app.insert_resource(Enabled(false));
        let widget = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
        app.update();
        assert!(app.world().entity(widget).contains::<InteractionDisabled>());

        app.world_mut().entity_mut(widget).remove::<RunOperation>();
        app.world_mut().flush();
        assert!(!app.world().entity(widget).contains::<InteractionDisabled>());
    }

    mod tooltips {
        use bevy_ui_widgets::{popover::PopoverSide, Tooltip};

        use super::*;
        use crate::{NoOperationTooltip, OperationTooltip, OperationTooltipOptions};

        fn text(app: &App, widget: Entity) -> Option<String> {
            app.world()
                .get::<Tooltip>(widget)
                .map(|tooltip| tooltip.text.clone())
        }

        fn parts(app: &App, widget: Entity) -> Option<OperationTooltip> {
            app.world().get::<OperationTooltip>(widget).cloned()
        }

        fn up_to(limit: i64) -> RunOperation {
            RunOperation::new::<UpToWithReason>()
                .with_args(OperationArgs::new().with("limit", limit))
        }

        #[test]
        fn bound_widget_gets_a_tooltip_with_label_and_description() {
            let mut app = test_app();
            let widget = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            assert_eq!(
                text(&app, widget).as_deref(),
                Some("Greet\nAdds a greeting to the log")
            );
            assert_eq!(
                parts(&app, widget),
                Some(OperationTooltip {
                    label: Some("Greet".into()),
                    description: Some("Adds a greeting to the log".into()),
                    shortcut: None,
                    reason: None,
                })
            );
            assert_eq!(
                app.world().get::<Tooltip>(widget).unwrap().side,
                PopoverSide::Top
            );
        }

        #[cfg(feature = "keys")]
        #[test]
        fn tooltip_shows_the_bound_shortcut_and_follows_rebinding() {
            use bevy_input::keyboard::KeyCode;

            use crate::{KeyChord, OperationKeymap, OperationKeymapAppExt};

            let mut app = test_app();
            app.bind_operation::<Greet>(KeyChord::code(KeyCode::F5));
            let widget = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            assert_eq!(
                text(&app, widget).as_deref(),
                Some("Greet (F5)\nAdds a greeting to the log")
            );

            app.world_mut().resource_mut::<OperationKeymap>().replace(
                Greet::ID,
                &OperationArgs::new(),
                KeyChord::code(KeyCode::F6).with_ctrl(),
            );
            app.update();
            assert_eq!(
                parts(&app, widget).unwrap().shortcut.as_deref(),
                Some("Ctrl+F6")
            );

            app.world_mut()
                .resource_mut::<OperationKeymap>()
                .remove(Greet::ID, &OperationArgs::new());
            app.update();
            assert_eq!(parts(&app, widget).unwrap().shortcut, None);
        }

        #[test]
        fn reason_shows_while_unavailable_and_goes_when_available() {
            let mut app = reason_app();
            let widget = app.world_mut().spawn(up_to(3)).id();
            app.update();
            assert_eq!(
                text(&app, widget).as_deref(),
                Some("Up To\nRuns up to a limit\n2 short")
            );

            app.insert_resource(Ceiling(1));
            app.update();
            assert_eq!(
                text(&app, widget).as_deref(),
                Some("Up To\nRuns up to a limit")
            );
            assert_eq!(parts(&app, widget).unwrap().reason, None);
        }

        #[test]
        fn reason_is_asked_once_a_frame_for_each_shown_unavailable_pair_and_never_while_available()
        {
            let mut app = reason_app();
            for limit in [3, 3, 9] {
                app.world_mut().spawn(up_to(limit));
            }
            app.update();
            assert_eq!(reasons_asked(&app), 1);
            app.update();
            app.update();
            assert_eq!(reasons_asked(&app), 3);

            app.insert_resource(Ceiling(1));
            app.update();
            app.update();
            assert_eq!(reasons_asked(&app), 3);
        }

        #[test]
        fn reason_is_never_asked_for_a_pair_no_binding_shows() {
            let mut app = reason_app();
            app.world_mut().spawn((up_to(3), NoOperationTooltip));
            app.world_mut()
                .spawn((up_to(3), Tooltip::new("The app's own")));
            for _ in 0..4 {
                app.update();
            }
            assert_eq!(reasons_asked(&app), 0);

            let shown = app.world_mut().spawn(up_to(3)).id();
            app.update();
            assert_eq!(reasons_asked(&app), 1);
            assert_eq!(
                parts(&app, shown).unwrap().reason.as_deref(),
                Some("2 short")
            );
        }

        #[test]
        fn widgets_bound_with_different_args_get_their_own_reasons() {
            let mut app = reason_app();
            let low = app.world_mut().spawn(up_to(1)).id();
            let lower = app.world_mut().spawn(up_to(0)).id();
            let enough = app.world_mut().spawn(up_to(6)).id();
            app.update();
            assert_eq!(parts(&app, low).unwrap().reason.as_deref(), Some("4 short"));
            assert_eq!(
                parts(&app, lower).unwrap().reason.as_deref(),
                Some("5 short")
            );
            assert_eq!(parts(&app, enough).unwrap().reason, None);
        }

        #[test]
        fn unchanged_tooltip_is_not_written_again() {
            let mut app = reason_app();
            let widget = app.world_mut().spawn(up_to(3)).id();
            app.update();
            let written = app
                .world()
                .entity(widget)
                .get_ref::<Tooltip>()
                .unwrap()
                .last_changed();
            app.update();
            app.update();
            assert_eq!(
                app.world()
                    .entity(widget)
                    .get_ref::<Tooltip>()
                    .unwrap()
                    .last_changed(),
                written
            );
        }

        #[test]
        fn label_set_on_the_binding_is_used() {
            let mut app = test_app();
            let widget = app
                .world_mut()
                .spawn(RunOperation::new::<Greet>().with_label("Say Hello"))
                .id();
            app.update();
            assert_eq!(
                parts(&app, widget).unwrap().label.as_deref(),
                Some("Say Hello")
            );
        }

        #[test]
        fn tooltip_set_by_the_app_is_left_alone() {
            let mut app = test_app();
            let widget = app
                .world_mut()
                .spawn((RunOperation::new::<Greet>(), Tooltip::new("Mine")))
                .id();
            app.update();
            assert_eq!(text(&app, widget).as_deref(), Some("Mine"));
            assert_eq!(parts(&app, widget), None);

            let later = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            app.world_mut()
                .entity_mut(later)
                .insert(Tooltip::new("Replaced"));
            app.update();
            assert_eq!(text(&app, later).as_deref(), Some("Replaced"));
            assert_eq!(parts(&app, later), None);

            app.world_mut().entity_mut(later).remove::<RunOperation>();
            app.world_mut().flush();
            assert_eq!(text(&app, later).as_deref(), Some("Replaced"));
        }

        fn generated_greet_text() -> &'static str {
            "Greet\nAdds a greeting to the log"
        }

        fn warmup(app: &App, widget: Entity) -> Option<core::time::Duration> {
            app.world().get::<Tooltip>(widget).unwrap().warmup
        }

        #[test]
        fn app_tooltip_with_the_generated_text_stays_the_apps() {
            let slow = core::time::Duration::from_secs(2);
            let mut app = test_app();
            let widget = app
                .world_mut()
                .spawn((
                    RunOperation::new::<Greet>(),
                    Tooltip::new(generated_greet_text()).with_warmup(slow),
                ))
                .id();
            app.update();
            app.update();
            assert_eq!(parts(&app, widget), None);
            assert_eq!(warmup(&app, widget), Some(slow));

            app.world_mut().entity_mut(widget).remove::<RunOperation>();
            app.world_mut().flush();
            assert_eq!(warmup(&app, widget), Some(slow));
        }

        #[test]
        fn replacing_or_editing_the_bindings_tooltip_makes_it_the_apps() {
            let slow = core::time::Duration::from_secs(2);
            let mut app = test_app();
            let replaced = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            let edited = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            assert_eq!(
                text(&app, replaced).as_deref(),
                Some(generated_greet_text())
            );

            app.world_mut()
                .entity_mut(replaced)
                .insert(Tooltip::new(generated_greet_text()).with_warmup(slow));
            app.world_mut().get_mut::<Tooltip>(edited).unwrap().warmup = Some(slow);
            app.update();
            app.update();
            for widget in [replaced, edited] {
                assert_eq!(parts(&app, widget), None);
                assert_eq!(warmup(&app, widget), Some(slow));
                app.world_mut().entity_mut(widget).remove::<RunOperation>();
                app.world_mut().flush();
                assert_eq!(text(&app, widget).as_deref(), Some(generated_greet_text()));
            }
        }

        #[test]
        fn opting_out_removes_and_keeps_away_the_tooltip() {
            let mut app = test_app();
            let opted_out = app
                .world_mut()
                .spawn((RunOperation::new::<Greet>(), NoOperationTooltip))
                .id();
            let widget = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            assert_eq!(text(&app, opted_out), None);
            assert!(text(&app, widget).is_some());

            app.world_mut()
                .entity_mut(widget)
                .insert(NoOperationTooltip);
            app.update();
            assert_eq!(text(&app, widget), None);
            assert_eq!(parts(&app, widget), None);
        }

        #[test]
        fn removing_the_binding_removes_the_tooltip_it_added() {
            let mut app = test_app();
            let widget = app.world_mut().spawn(RunOperation::new::<Greet>()).id();
            app.update();
            assert!(text(&app, widget).is_some());

            app.world_mut().entity_mut(widget).remove::<RunOperation>();
            app.world_mut().flush();
            assert_eq!(text(&app, widget), None);
            assert_eq!(parts(&app, widget), None);
        }

        #[test]
        fn menu_item_tooltip_leaves_out_what_the_item_shows() {
            let mut app = reason_app();
            let greet = app
                .world_mut()
                .spawn((
                    RunOperation::new::<Greet>(),
                    OperationTooltipOptions::MENU_ITEM,
                ))
                .id();
            let decline = app
                .world_mut()
                .spawn((
                    RunOperation::new::<Decline>(),
                    OperationTooltipOptions::MENU_ITEM,
                ))
                .id();
            let short = app
                .world_mut()
                .spawn((up_to(3), OperationTooltipOptions::MENU_ITEM))
                .id();
            app.update();
            assert_eq!(
                text(&app, greet).as_deref(),
                Some("Adds a greeting to the log")
            );
            let tooltip = app.world().get::<Tooltip>(greet).unwrap();
            assert_eq!(tooltip.side, PopoverSide::Left);
            assert!(!tooltip.show_on_focus);
            assert_eq!(text(&app, decline), None);
            assert_eq!(
                text(&app, short).as_deref(),
                Some("Runs up to a limit\n2 short")
            );
        }

        #[test]
        fn unknown_operation_gets_no_tooltip() {
            let mut app = test_app();
            let widget = app
                .world_mut()
                .spawn(RunOperation::by_id("test.missing"))
                .id();
            app.update();
            assert_eq!(text(&app, widget), None);
        }

        #[test]
        fn plain_text_puts_the_shortcut_after_the_label() {
            let tooltip = OperationTooltip {
                label: Some("Step".into()),
                description: Some("Runs one frame".into()),
                shortcut: Some("F10".into()),
                reason: Some("Time is not paused".into()),
            };
            assert_eq!(
                tooltip.text(),
                "Step (F10)\nRuns one frame\nTime is not paused"
            );
            let reason_only = OperationTooltip {
                reason: Some("Already there".into()),
                ..Default::default()
            };
            assert_eq!(reason_only.text(), "Already there");
        }
    }

    mod context_menus {
        use bevy_math::Vec2;
        use bevy_ui_widgets::ContextMenuRequest;

        use super::*;
        use crate::{OperationMenuItem, ShowOperationContextMenu};

        const CONTEXT: &str = "test.context";

        #[derive(Resource, Default)]
        struct Shown(Vec<Vec<OperationMenuItem>>);

        fn context_app() -> App {
            let mut app = test_app();
            app.register_operation::<Scale>()
                .init_resource::<Shown>()
                .add_observer(
                    |show: On<ShowOperationContextMenu>, mut shown: ResMut<Shown>| {
                        shown.0.push(show.items.clone());
                    },
                );
            app
        }

        fn open(app: &mut App, args: OperationArgs) -> Option<Vec<OperationMenuItem>> {
            let target = app
                .world_mut()
                .spawn(OperationContextMenu::new(CONTEXT).with_args(args))
                .id();
            app.world_mut().trigger(ContextMenuRequest {
                entity: target,
                position: Vec2::ZERO,
                camera: None,
            });
            app.world_mut().flush();
            app.world_mut().resource_mut::<Shown>().0.pop()
        }

        fn runs(items: &[OperationMenuItem]) -> Vec<RunOperation> {
            items
                .iter()
                .filter_map(|item| match item {
                    OperationMenuItem::Operation { run, .. } => Some(run.clone()),
                    _ => None,
                })
                .collect()
        }

        fn activate_all(app: &mut App, items: &[OperationMenuItem]) {
            for run in runs(items) {
                let item = app.world_mut().spawn(run).id();
                app.world_mut().trigger(Activate { entity: item });
            }
            app.world_mut().flush();
        }

        #[test]
        fn items_run_their_operations_with_target_args_filling_unset_parameters() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Greet>())
                .add_context_menu_entry(CONTEXT, OperationMenuEntry::Separator)
                .add_context_menu_entry(
                    CONTEXT,
                    OperationMenuEntry::operation::<Scale>()
                        .with_args(OperationArgs::new().with("factor", 2.0))
                        .with_label("Double"),
                );

            let items = open(
                &mut app,
                OperationArgs::new()
                    .with("name", "target")
                    .with("factor", 9.0),
            )
            .unwrap();

            assert_eq!(items.len(), 3);
            assert!(
                matches!(&items[0], OperationMenuItem::Operation { label, .. } if label == "Greet")
            );
            assert_eq!(items[1], OperationMenuItem::Separator);
            assert!(
                matches!(&items[2], OperationMenuItem::Operation { label, .. } if label == "Double")
            );
            activate_all(&mut app, &items);
            assert_eq!(log(&app), ["hello target", "Some(2.0)"]);
        }

        #[test]
        fn target_arg_the_operation_does_not_declare_is_not_passed() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Decline>());
            let failed = count_failures(&mut app);

            let items = open(&mut app, OperationArgs::new().with("name", "target")).unwrap();

            assert_eq!(runs(&items), [RunOperation::new::<Decline>()]);
            activate_all(&mut app, &items);
            assert!(!failed.load(Ordering::Relaxed));
        }

        #[test]
        fn items_of_unavailable_operations_are_disabled() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Greet>())
                .add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Decline>())
                .insert_resource(Enabled(false));
            let items = open(&mut app, OperationArgs::new()).unwrap();

            let widgets: Vec<Entity> = runs(&items)
                .into_iter()
                .map(|run| app.world_mut().spawn(run).id())
                .collect();
            app.update();

            assert!(app
                .world()
                .entity(widgets[0])
                .contains::<InteractionDisabled>());
            assert!(!app
                .world()
                .entity(widgets[1])
                .contains::<InteractionDisabled>());
        }

        #[test]
        fn target_arg_of_another_kind_is_not_passed() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Greet>());

            let items = open(&mut app, OperationArgs::new().with("name", 3)).unwrap();

            assert_eq!(runs(&items), [RunOperation::new::<Greet>()]);
        }

        #[test]
        fn item_missing_a_required_argument_is_left_out() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Scale>())
                .add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Decline>());

            let items = open(&mut app, OperationArgs::new()).unwrap();
            assert_eq!(runs(&items), [RunOperation::new::<Decline>()]);

            let items = open(&mut app, OperationArgs::new().with("factor", 3)).unwrap();
            assert_eq!(
                runs(&items),
                [
                    RunOperation::new::<Scale>().with_args(OperationArgs::new().with("factor", 3)),
                    RunOperation::new::<Decline>()
                ]
            );
        }

        #[test]
        fn context_without_entries_opens_nothing() {
            let mut app = context_app();
            app.add_context_menu_entry("test.other", OperationMenuEntry::operation::<Greet>());

            assert_eq!(open(&mut app, OperationArgs::new()), None);
        }

        #[test]
        fn entry_added_later_shows_in_the_next_menu() {
            let mut app = context_app();
            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Greet>());
            assert_eq!(open(&mut app, OperationArgs::new()).unwrap().len(), 1);

            app.add_context_menu_entry(CONTEXT, OperationMenuEntry::operation::<Decline>());

            assert_eq!(open(&mut app, OperationArgs::new()).unwrap().len(), 2);
        }

        #[test]
        fn submenu_items_get_target_args_and_empty_submenus_are_left_out() {
            let mut app = context_app();
            app.add_context_menu_entry(
                CONTEXT,
                OperationMenuEntry::submenu("Say", [OperationMenuEntry::operation::<Greet>()]),
            )
            .add_context_menu_entry(CONTEXT, OperationMenuEntry::submenu("Empty", []));

            let items = open(&mut app, OperationArgs::new().with("name", "nested")).unwrap();

            assert_eq!(items.len(), 1);
            let OperationMenuItem::Submenu { title, items } = &items[0] else {
                panic!("expected a submenu, got {:?}", items[0]);
            };
            assert_eq!(title, "Say");
            activate_all(&mut app, items);
            assert_eq!(log(&app), ["hello nested"]);
        }
    }
}
