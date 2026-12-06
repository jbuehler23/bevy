use super::*;
use crate::{entity_tree::InspectorUi, InspectorPanelPlacement};
use bevy_app::{TaskPoolPlugin, Update};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_clipboard::{Clipboard, ClipboardRead};
use bevy_ecs::schedule::{Schedule, ScheduleLabel, SystemSet};
use bevy_feathers::controls::FeathersTooltipContent;
use bevy_operations::{
    Operation, OperationArgs, OperationContextMenu, OperationContextMenus, OperationMenuEntry,
    OperationResult, OperationsWorldExt, RunOperation,
};
use bevy_time::TimeUpdateStrategy;
use bevy_ui_widgets::DockEdge;
use bevy_ui_widgets::{popover::PopoverAnchor, ShowTooltip, Tooltip};

use super::operations::{
    system_args, CopySystemName, ShowSystem, ShowSystemConflicts, SYSTEM_CONTEXT,
};

#[derive(Resource, Default)]
struct Score(u32);

#[derive(Resource, Default)]
struct Gate(bool);

#[derive(Resource, Default)]
struct Cheers(u32);

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct Scoring;

fn earn(mut score: ResMut<Score>) {
    score.0 += 1;
}

fn spend(mut score: ResMut<Score>) {
    score.0 = score.0.saturating_sub(1);
}

fn show(_: Res<Score>) {}

fn celebrate(mut cheers: ResMut<Cheers>) {
    cheers.0 += 1;
}

fn tally(_: Res<Cheers>) {}

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorSchedulesPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app
}

/// Adds to `Update` the app's `earn` then `show`, in the `Scoring` set, `spend`, which writes the
/// score with no ordering against them, and `celebrate`, which only runs while the gate is open.
/// `PostUpdate` gets `tally`, which may run alongside anything.
fn add_game(app: &mut App) {
    app.init_resource::<Score>()
        .init_resource::<Gate>()
        .init_resource::<Cheers>()
        .add_systems(
            Update,
            (
                (
                    IntoSystem::into_system(earn).with_name("my_game::earn"),
                    IntoSystem::into_system(show).with_name("my_game::show"),
                )
                    .chain()
                    .in_set(Scoring),
                IntoSystem::into_system(spend).with_name("my_game::spend"),
                IntoSystem::into_system(celebrate)
                    .with_name("my_game::celebrate")
                    .run_if(|gate: Res<Gate>| gate.0),
            ),
        )
        .add_systems(
            PostUpdate,
            IntoSystem::into_system(tally)
                .with_name("my_game::tally")
                .ambiguous_with_all(),
        );
}

/// Spawns a panel body holding the engine checkbox, a count line, a note and a list.
fn spawn_list(app: &mut App) -> Entity {
    let world = app.world_mut();
    let body = world.spawn(InspectorUi).id();
    world.spawn((ScheduleListEngineToggle, Node::default(), ChildOf(body)));
    world.spawn((ScheduleListCount, Text::default(), ChildOf(body)));
    world.spawn((
        ScheduleListNote,
        Text::default(),
        Node {
            display: Display::None,
            ..Default::default()
        },
        ChildOf(body),
    ));
    world
        .spawn((
            InspectorScheduleList::default(),
            SelectedTreeItem::default(),
            ChildOf(body),
        ))
        .id()
}

fn game_app() -> (App, Entity) {
    let mut app = test_app();
    add_game(&mut app);
    let list = spawn_list(&mut app);
    app.update();
    sync(&mut app);
    (app, list)
}

fn sync(app: &mut App) {
    app.world_mut()
        .resource_mut::<ScheduleListSync>()
        .set_dirty();
    app.update();
    app.update();
}

fn filter_of(app: &mut App, list: Entity) -> Mut<'_, ScheduleListFilter> {
    app.world_mut().get_mut::<ScheduleListFilter>(list).unwrap()
}

fn schedule_rows(app: &App, list: Entity) -> Vec<Entity> {
    let world = app.world();
    children_with::<InspectorScheduleRow>(world, rows_container(world, list)).collect()
}

fn schedule_names(app: &App, list: Entity) -> Vec<String> {
    schedule_rows(app, list)
        .into_iter()
        .map(|row| {
            app.world()
                .get::<ScheduleRowShown>(row)
                .unwrap()
                .label
                .text
                .clone()
        })
        .collect()
}

fn schedule_row(app: &App, list: Entity, name: &str) -> Entity {
    schedule_rows(app, list)
        .into_iter()
        .find(|row| {
            app.world()
                .get::<ScheduleRowShown>(*row)
                .unwrap()
                .label
                .text
                == name
        })
        .unwrap()
}

fn system_rows(app: &App, schedule_row: Entity) -> Vec<Entity> {
    let world = app.world();
    child_with::<FeathersTreeItemChildren>(world, schedule_row)
        .map(|container| children_with::<InspectorSystemRow>(world, container).collect())
        .unwrap_or_default()
}

fn shown_of(app: &App, row: Entity) -> SystemRowShown {
    app.world().get::<SystemRowShown>(row).unwrap().clone()
}

fn system_names(app: &App, schedule_row: Entity) -> Vec<String> {
    system_rows(app, schedule_row)
        .into_iter()
        .map(|row| shown_of(app, row).label.text)
        .collect()
}

fn system_row(app: &App, schedule_row: Entity, name: &str) -> Entity {
    system_rows(app, schedule_row)
        .into_iter()
        .find(|row| shown_of(app, *row).label.text == name)
        .unwrap()
}

fn expand(app: &mut App, row: Entity) {
    app.world_mut().entity_mut(row).insert(Expanded);
    app.update();
}

fn counts(app: &App, list: Entity) -> ScheduleListCounts {
    app.world().get::<ScheduleListCounts>(list).unwrap().clone()
}

fn count_line(app: &App, list: Entity) -> String {
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let line = descendant_with::<ScheduleListCount>(app.world(), body).unwrap();
    app.world().get::<Text>(line).unwrap().0.clone()
}

fn tooltip_of(app: &App, row: Entity) -> String {
    let header = child_with::<FeathersTreeItemHeader>(app.world(), row).unwrap();
    app.world().get::<Tooltip>(header).unwrap().text.clone()
}

fn update_row(app: &mut App, list: Entity) -> Entity {
    let row = schedule_row(app, list, "Update");
    expand(app, row);
    row
}

fn key_in_update(app: &App, name: &str) -> SystemKey {
    app.world()
        .resource::<ScheduleCatalog>()
        .get(Update.intern())
        .unwrap()
        .record
        .systems
        .iter()
        .find(|system| system.name == name)
        .unwrap()
        .key
}

fn args_in_update(app: &App, name: &str) -> OperationArgs {
    system_args(app.world(), Update.intern(), key_in_update(app, name)).unwrap()
}

fn header_of(app: &App, row: Entity) -> Entity {
    child_with::<FeathersTreeItemHeader>(app.world(), row).unwrap()
}

fn conflict_rows(app: &App, system_row: Entity) -> Vec<Entity> {
    let world = app.world();
    child_with::<FeathersTreeItemChildren>(world, system_row)
        .map(|container| children_with::<InspectorConflictRow>(world, container).collect())
        .unwrap_or_default()
}

#[test]
fn schedule_rows_show_their_system_and_conflict_counts() {
    let (app, list) = game_app();
    assert_eq!(schedule_names(&app, list), ["Update", "PostUpdate"]);
    let row = schedule_row(&app, list, "Update");
    let shown = app.world().get::<ScheduleRowShown>(row).unwrap();
    assert_eq!((shown.listed, shown.more, shown.conflicts), (4, 0, 2));
    assert!(app.world().get::<Expanded>(row).is_none());
    assert!(system_rows(&app, row).is_empty());
    let label = descendant_with::<ScheduleRowLabel>(app.world(), row).unwrap();
    let spans: Vec<String> = app
        .world()
        .get::<Children>(label)
        .unwrap()
        .iter()
        .map(|span| app.world().get::<TextSpan>(*span).unwrap().0.clone())
        .collect();
    assert_eq!(spans, ["   4 systems, ", "2 conflicts"]);
}

#[test]
fn expanding_a_schedule_lists_its_systems_in_run_order() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    let names = system_names(&app, row);
    assert_eq!(names.len(), 4);
    let at = |name: &str| names.iter().position(|shown| shown == name).unwrap();
    assert!(at("earn") < at("show"));
    let world = app.world();
    let schedule = world.resource::<Schedules>().get(Update).unwrap();
    let record = schedule_record(world, schedule);
    let mut positions = Vec::new();
    for system_row in system_rows(&app, row) {
        let shown = shown_of(&app, system_row);
        let key = app
            .world()
            .get::<InspectorSystemRow>(system_row)
            .unwrap()
            .system;
        let index = record.systems.iter().position(|s| s.key == key).unwrap();
        assert_eq!(shown.position, index + 1);
        assert_eq!(record.systems[index].name, shown.label.text);
        positions.push(shown.position);
    }
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    let earn = shown_of(&app, system_row(&app, row, "earn"));
    assert_eq!(earn.sets, "Scoring");
    assert_eq!(earn.conflicts, 1);
    let spend = shown_of(&app, system_row(&app, row, "spend"));
    assert_eq!((spend.sets.as_str(), spend.conflicts), ("", 2));
    assert_eq!(
        shown_of(&app, system_row(&app, row, "celebrate")).conflicts,
        0
    );
}

#[test]
fn a_system_row_with_conflicts_expands_to_the_systems_and_data_it_conflicts_on() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    let spend = system_row(&app, row, "spend");
    let celebrate = system_row(&app, row, "celebrate");
    assert!(app.world().get::<TreeItem>(spend).unwrap().expandable);
    assert!(!app.world().get::<TreeItem>(celebrate).unwrap().expandable);
    expand(&mut app, spend);
    let conflicts: Vec<ConflictRowShown> = conflict_rows(&app, spend)
        .into_iter()
        .map(|row| app.world().get::<ConflictRowShown>(row).unwrap().clone())
        .collect();
    let mut names: Vec<&str> = conflicts.iter().map(|shown| shown.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["earn", "show"]);
    assert!(conflicts.iter().all(|shown| shown.data == "on Score"));
}

#[test]
fn the_filter_matches_system_set_and_schedule_names_and_expands_the_matches() {
    let (mut app, list) = game_app();
    filter_of(&mut app, list).query = "spend".into();
    app.update();
    assert_eq!(schedule_names(&app, list), ["Update"]);
    let row = schedule_row(&app, list, "Update");
    assert!(app.world().get::<Expanded>(row).is_some());
    assert_eq!(system_names(&app, row), ["spend"]);
    assert_eq!(
        shown_of(&app, system_row(&app, row, "spend")).label.matched,
        [0, 1, 2, 3, 4]
    );

    filter_of(&mut app, list).query = "scoring".into();
    app.update();
    let mut names = system_names(&app, row);
    names.sort();
    assert_eq!(names, ["earn", "show"]);

    filter_of(&mut app, list).query = "PostUpd".into();
    app.update();
    assert_eq!(schedule_names(&app, list), ["PostUpdate"]);
    let row = schedule_row(&app, list, "PostUpdate");
    assert_eq!(system_names(&app, row), ["tally"]);
    assert!(!app
        .world()
        .get::<ScheduleRowShown>(row)
        .unwrap()
        .label
        .matched
        .is_empty());

    filter_of(&mut app, list).query.clear();
    app.update();
    assert_eq!(schedule_names(&app, list), ["Update", "PostUpdate"]);
    assert!(schedule_rows(&app, list)
        .into_iter()
        .all(|row| app.world().get::<Expanded>(row).is_none()));
}

#[test]
fn a_whole_word_match_ranks_before_scattered_matches() {
    let mut app = test_app();
    app.init_resource::<Cheers>().add_systems(
        Update,
        (
            IntoSystem::into_system(celebrate).with_name("my_game::scatter_cheers_order"),
            IntoSystem::into_system(tally).with_name("my_game::tally_score"),
        )
            .chain(),
    );
    let list = spawn_list(&mut app);
    app.update();
    sync(&mut app);
    filter_of(&mut app, list).query = "sco".into();
    app.update();
    let row = schedule_row(&app, list, "Update");
    assert_eq!(
        system_names(&app, row),
        ["tally_score", "scatter_cheers_order"]
    );
    filter_of(&mut app, list).query = "scr".into();
    app.update();
    assert_eq!(
        system_names(&app, row),
        ["scatter_cheers_order", "tally_score"]
    );
}

#[test]
fn hide_engine_leaves_out_the_engines_systems() {
    let (mut app, list) = game_app();
    let hidden = counts(&app, list);
    assert!(hidden.engine > 0);
    assert!(!schedule_names(&app, list).contains(&"First".to_string()));

    filter_of(&mut app, list).hide_engine = false;
    app.update();
    let shown = counts(&app, list);
    assert_eq!(shown.engine, 0);
    assert_eq!(shown.systems, hidden.systems + hidden.engine);
    let names = schedule_names(&app, list);
    let at = |name: &str| names.iter().position(|shown| shown == name).unwrap();
    assert!(at("First") < at("Update"));
    assert!(at("Update") < at("PostUpdate"));
    assert!(at("PostUpdate") < at("Last"));
}

#[test]
fn conflicts_only_expands_the_schedules_with_conflicts_and_lists_their_conflicting_systems() {
    let (mut app, list) = game_app();
    filter_of(&mut app, list).conflicts_only = true;
    app.update();
    assert_eq!(schedule_names(&app, list), ["Update"]);
    let row = schedule_row(&app, list, "Update");
    assert!(app.world().get::<Expanded>(row).is_some());
    let mut names = system_names(&app, row);
    names.sort();
    assert_eq!(names, ["earn", "show", "spend"]);
    let counts = counts(&app, list);
    assert_eq!(counts.quiet, 2);
    assert_eq!(counts.conflicts, 2);
}

fn not_run(schedules: usize) -> String {
    match schedules {
        0 => String::new(),
        1 => ", 1 schedule not run yet".to_string(),
        schedules => format!(", {schedules} schedules not run yet"),
    }
}

#[test]
fn the_count_line_says_what_each_control_hides() {
    let (mut app, list) = game_app();
    let counts = counts(&app, list);
    assert_eq!(
        (counts.systems, counts.schedules, counts.conflicts),
        (5, 2, 2)
    );
    assert_eq!(
        count_line(&app, list),
        format!(
            "5 systems in 2 schedules, {} engine hidden, 2 conflicts{}",
            counts.engine,
            not_run(counts.not_run)
        )
    );
    filter_of(&mut app, list).query = "earn".into();
    filter_of(&mut app, list).conflicts_only = true;
    app.update();
    assert_eq!(
        count_line(&app, list),
        format!(
            "1 system in 1 schedule, 2 filtered, {} engine hidden, 2 without conflicts hidden, 1 conflict{}",
            counts.engine,
            not_run(counts.not_run)
        )
    );
    let line = ScheduleListCounts {
        systems: 3,
        schedules: 1,
        more: 4,
        not_run: 2,
        ..Default::default()
    };
    assert_eq!(
        line.to_string(),
        "3 systems in 1 schedule, 4 more, 0 conflicts, 2 schedules not run yet"
    );
}

#[test]
fn each_schedule_lists_at_most_max_rows_systems() {
    let (mut app, list) = game_app();
    app.world_mut()
        .get_mut::<InspectorScheduleList>(list)
        .unwrap()
        .max_rows = 3;
    let row = update_row(&mut app, list);
    sync(&mut app);
    assert_eq!(system_rows(&app, row).len(), 3);
    let shown = app.world().get::<ScheduleRowShown>(row).unwrap();
    assert_eq!((shown.listed, shown.more), (3, 1));
    let container = child_with::<FeathersTreeItemChildren>(app.world(), row).unwrap();
    let last = *app
        .world()
        .get::<Children>(container)
        .unwrap()
        .last()
        .unwrap();
    assert!(app.world().get::<MoreRow>(last).is_some());
    let label = descendant_with::<MoreRowLabel>(app.world(), last).unwrap();
    assert_eq!(app.world().get::<Text>(label).unwrap().0, "1 more");
    assert_eq!(counts(&app, list).more, 1);
}

#[test]
fn a_system_added_at_runtime_appears_after_the_structure_refresh() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    app.add_systems(
        Update,
        IntoSystem::into_system(show).with_name("my_game::late"),
    );
    app.update();
    assert!(!system_names(&app, row).contains(&"late".to_string()));
    sync(&mut app);
    assert!(system_names(&app, row).contains(&"late".to_string()));
    assert_eq!(app.world().get::<ScheduleRowShown>(row).unwrap().listed, 5);
}

#[test]
fn post_update_is_listed_though_the_panel_refreshes_in_it() {
    let (mut app, list) = game_app();
    for _ in 0..4 {
        sync(&mut app);
    }
    assert_eq!(schedule_names(&app, list), ["Update", "PostUpdate"]);
    let row = schedule_row(&app, list, "PostUpdate");
    expand(&mut app, row);
    sync(&mut app);
    assert_eq!(system_names(&app, row), ["tally"]);
    let tally = system_row(&app, row, "tally");
    assert_eq!(shown_of(&app, tally).age, None);
    assert!(tooltip_of(&app, tally).contains("Last run: 1 frame ago"));
    let row = update_row(&mut app, list);
    assert_eq!(system_names(&app, row).len(), 4);
}

#[test]
fn a_hidden_list_does_no_work_until_it_is_shown() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    sync(&mut app);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let refreshed = |app: &App| {
        app.world()
            .entity(list)
            .get_ref::<ListedSchedules>()
            .unwrap()
            .last_changed()
    };
    let before = refreshed(&app);
    let revision = app.world().resource::<ScheduleCatalog>().revision;

    app.world_mut().entity_mut(body).insert(Visibility::Hidden);
    app.add_systems(
        Update,
        IntoSystem::into_system(show).with_name("my_game::bonus"),
    );
    for _ in 0..3 {
        sync(&mut app);
    }
    filter_of(&mut app, list).query = "bonus".into();
    app.update();
    assert_eq!(refreshed(&app), before);
    assert_eq!(app.world().resource::<ScheduleCatalog>().revision, revision);
    assert!(!system_names(&app, row).contains(&"bonus".to_string()));

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();
    assert_ne!(refreshed(&app), before);
    app.update();
    let row = schedule_row(&app, list, "Update");
    assert_eq!(system_names(&app, row), ["bonus"]);
}

#[test]
fn an_idle_refresh_rebuilds_no_rows_and_no_tooltips() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    sync(&mut app);
    let rows = system_rows(&app, row);
    let labels: Vec<Entity> = rows
        .iter()
        .map(|row| descendant_with::<SystemRowLabel>(app.world(), *row).unwrap())
        .collect();
    let headers: Vec<Entity> = rows.iter().map(|row| header_of(&app, *row)).collect();
    let changed = |app: &App| -> Vec<_> {
        let labels = labels.iter().map(|label| {
            app.world()
                .entity(*label)
                .get_ref::<InspectorRowLabel>()
                .unwrap()
                .last_changed()
        });
        let tooltips = headers.iter().flat_map(|header| {
            let header = app.world().entity(*header);
            [
                header.get_ref::<Tooltip>().unwrap().last_changed(),
                header
                    .get_ref::<FeathersTooltipContent>()
                    .unwrap()
                    .last_changed(),
            ]
        });
        labels.chain(tooltips).collect()
    };
    let before = changed(&app);
    let schedule = app.world().get::<ScheduleRowShown>(row).cloned();
    for _ in 0..3 {
        sync(&mut app);
    }
    assert_eq!(system_rows(&app, row), rows);
    assert_eq!(changed(&app), before);
    assert_eq!(app.world().get::<ScheduleRowShown>(row).cloned(), schedule);
}

#[test]
fn the_tick_is_added_to_a_tooltip_when_it_is_shown() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    sync(&mut app);
    let earn = system_row(&app, row, "earn");
    let header = header_of(&app, earn);
    assert!(!tooltip_of(&app, earn).contains("tick"));
    app.world_mut().trigger(ShowTooltip {
        entity: header,
        anchor: PopoverAnchor::Entity(header),
    });
    app.update();
    assert!(tooltip_of(&app, earn).contains("Last run: 1 frame ago, tick "));
}

#[test]
fn a_system_held_back_by_its_run_condition_reads_as_never_run_until_it_runs() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    sync(&mut app);
    let celebrate = system_row(&app, row, "celebrate");
    assert_eq!(shown_of(&app, celebrate).age.as_deref(), Some("never ran"));
    assert!(tooltip_of(&app, celebrate).contains("Last run: never"));

    app.world_mut().resource_mut::<Gate>().0 = true;
    sync(&mut app);
    assert_eq!(shown_of(&app, celebrate).age, None);
    assert!(tooltip_of(&app, celebrate).contains("Last run: 1 frame ago"));

    app.world_mut().resource_mut::<Gate>().0 = false;
    for _ in 0..40 {
        app.update();
    }
    sync(&mut app);
    let age = shown_of(&app, celebrate).age.unwrap();
    assert!(age.starts_with("ran ") && age.ends_with(" ago"), "{age}");
    assert_eq!(shown_of(&app, system_row(&app, row, "earn")).age, None);
}

#[test]
fn rows_have_tooltips_with_paths_sets_and_conflicting_data() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    app.update();
    let earn = system_row(&app, row, "earn");
    let position = shown_of(&app, earn).position;
    let tooltip = tooltip_of(&app, earn);
    let lines: Vec<&str> = tooltip.lines().collect();
    assert_eq!(lines[0], "System: my_game::earn");
    assert_eq!(
        lines[1],
        format!("Schedule: Update, position {position} of 4")
    );
    assert_eq!(lines[2], "Sets: Scoring");
    assert_eq!(lines[3], "Exclusive: no");
    assert_eq!(lines[4], "Deferred parameters: no");
    assert_eq!(lines[5], "Last run: 1 frame ago");
    assert_eq!(lines[6], "Conflicts: 1");

    expand(&mut app, earn);
    let conflict = conflict_rows(&app, earn)[0];
    let tooltip = tooltip_of(&app, conflict);
    let lines: Vec<&str> = tooltip.lines().collect();
    assert_eq!(
        lines[0],
        "my_game::earn and my_game::spend have no ordering between them and conflict on:"
    );
    assert!(lines[1].ends_with("schedule_list::tests::Score"));
}

#[test]
fn the_row_menu_copies_the_system_name_and_shows_its_conflicts() {
    let (mut app, list) = game_app();
    app.init_resource::<Clipboard>();
    let row = update_row(&mut app, list);
    let spend = system_row(&app, row, "spend");
    let header = header_of(&app, spend);
    let menu = app.world().get::<OperationContextMenu>(header).unwrap();
    assert_eq!(menu.context, SYSTEM_CONTEXT);
    let args = args_in_update(&app, "spend");
    assert_eq!(menu.args, args);
    assert_eq!(args.get_str("system"), Some("my_game::spend"));
    assert_eq!(args.get_i64("occurrence"), Some(0));
    assert_eq!(
        app.world()
            .resource::<OperationContextMenus>()
            .entries(SYSTEM_CONTEXT),
        [
            OperationMenuEntry::operation::<CopySystemName>(),
            OperationMenuEntry::operation::<ShowSystemConflicts>()
        ]
    );

    let world = app.world_mut();
    let result = world
        .run_operation_with::<CopySystemName>(args.clone())
        .unwrap();
    assert_eq!(result, OperationResult::Finished);
    let ClipboardRead::Ready(Ok(text)) = world.resource_mut::<Clipboard>().fetch_text() else {
        panic!("the clipboard holds no text");
    };
    assert_eq!(text, "my_game::spend");

    let result = world
        .run_operation_with::<ShowSystemConflicts>(args.clone())
        .unwrap();
    assert_eq!(result, OperationResult::Finished);
    app.update();
    let filter = app.world().get::<ScheduleListFilter>(list).unwrap();
    assert_eq!(filter.query, "spend");
    assert!(filter.conflicts_only && filter.hide_engine);
    let row = schedule_row(&app, list, "Update");
    assert_eq!(system_names(&app, row), ["spend"]);

    let celebrate = args_in_update(&app, "celebrate");
    let world = app.world_mut();
    assert_eq!(
        world
            .operation_unavailable_reason(ShowSystemConflicts::ID, celebrate)
            .unwrap(),
        Some("The system has no conflicts".into())
    );
    assert_eq!(
        world
            .operation_unavailable_reason(
                CopySystemName::ID,
                args.with("system", "my_game::gone".to_string())
            )
            .unwrap(),
        Some("The schedule has no such system".into())
    );
}

#[test]
fn the_conflict_link_selects_and_reveals_the_other_system() {
    let (mut app, list) = game_app();
    let earn = key_in_update(&app, "earn");
    let args = args_in_update(&app, "spend");
    app.world_mut()
        .run_operation_with::<ShowSystemConflicts>(args)
        .unwrap();
    app.update();
    let row = schedule_row(&app, list, "Update");
    let spend_row = system_row(&app, row, "spend");
    expand(&mut app, spend_row);
    let conflict = conflict_rows(&app, spend_row)
        .into_iter()
        .find(|row| app.world().get::<InspectorConflictRow>(*row).unwrap().other == earn)
        .unwrap();
    let link = descendant_with::<ConflictRowName>(app.world(), conflict).unwrap();
    let run = app.world().get::<RunOperation>(link).unwrap().clone();
    assert_eq!(run.id, ShowSystem::ID);
    assert_eq!(run.args, args_in_update(&app, "earn"));

    app.world_mut()
        .run_operation_with::<ShowSystem>(run.args)
        .unwrap();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(
        app.world().get::<ScheduleListFilter>(list).unwrap().query,
        "spend"
    );
    let earn_row = system_row(&app, row, "earn");
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(earn_row)
    );
}

#[test]
fn a_revealed_system_past_the_row_limit_is_listed_and_selected() {
    let (mut app, list) = game_app();
    app.world_mut()
        .get_mut::<InspectorScheduleList>(list)
        .unwrap()
        .max_rows = 1;
    let row = update_row(&mut app, list);
    sync(&mut app);
    assert_eq!(system_rows(&app, row).len(), 1);
    let hidden = ["earn", "show", "spend", "celebrate"]
        .into_iter()
        .find(|name| !system_names(&app, row).contains(&name.to_string()))
        .unwrap();
    let args = args_in_update(&app, hidden);
    app.world_mut()
        .run_operation_with::<ShowSystem>(args)
        .unwrap();
    for _ in 0..4 {
        app.update();
    }
    let names = system_names(&app, row);
    assert_eq!(names.len(), 2);
    assert!(names.contains(&hidden.to_string()));
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(system_row(&app, row, hidden))
    );
    let shown = app.world().get::<ScheduleRowShown>(row).unwrap();
    assert_eq!((shown.listed, shown.more), (2, 2));
}

#[test]
fn a_system_that_cannot_be_shown_is_named_in_the_count_line() {
    let (mut app, list) = game_app();
    let tally = app
        .world()
        .resource::<ScheduleCatalog>()
        .get(PostUpdate.intern())
        .unwrap()
        .record
        .systems
        .iter()
        .find(|system| system.name == "tally")
        .unwrap()
        .key;
    app.world_mut().entity_mut(list).insert(ScheduleListPin {
        schedule: Update.intern(),
        system: tally,
        name: "tally".into(),
    });
    app.update();
    assert!(count_line(&app, list).ends_with(", tally is no longer in its schedule"));
}

#[test]
fn the_plugin_registers_the_panel_at_the_bottom_without_an_icon() {
    let app = test_app();
    let panels = app.world().resource::<InspectorPanels>();
    let panel = panels.get(InspectorPanels::SCHEDULES).unwrap();
    assert_eq!(panel.title(), "Schedules");
    assert_eq!(
        panel.placement(),
        &InspectorPanelPlacement::edge(DockEdge::Bottom)
    );
    assert!(panel.icon().is_none());
}

#[test]
fn without_the_plugin_there_is_no_panel_and_no_schedule_operations() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorPlugin,
    ));
    let world = app.world_mut();
    assert!(world
        .resource::<InspectorPanels>()
        .get(InspectorPanels::SCHEDULES)
        .is_none());
    assert!(!world.contains_resource::<ScheduleCatalog>());
    assert!(world
        .is_operation_available_with(
            ShowSystem::ID,
            OperationArgs::new()
                .with("schedule", 0)
                .with("system", "my_game::earn".to_string())
        )
        .is_err());
}

#[test]
fn the_note_says_what_is_missing_without_names_main_or_a_local_world() {
    assert_eq!(note_text(false, true, false), None);
    assert_eq!(note_text(false, false, false).as_deref(), Some(NAMES_NOTE));
    assert_eq!(
        note_text(true, true, false).as_deref(),
        Some(LOCAL_ONLY_NOTE)
    );
    assert_eq!(note_text(false, true, true).as_deref(), Some(NO_MAIN_NOTE));
    assert_eq!(
        note_text(true, false, false),
        Some(format!("{LOCAL_ONLY_NOTE}\n{NAMES_NOTE}"))
    );
}

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Frame;

#[test]
fn an_app_that_does_not_run_main_gets_a_note() {
    let mut app = test_app();
    add_game(&mut app);
    app.add_systems(Frame, |world: &mut World| {
        world.run_schedule(bevy_app::First);
        world.run_schedule(PostUpdate);
    });
    app.main_mut().update_schedule = Some(Frame.intern());
    let list = spawn_list(&mut app);
    for _ in 0..3 {
        sync(&mut app);
    }
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let note = descendant_with::<ScheduleListNote>(app.world(), body).unwrap();
    assert_eq!(app.world().get::<Text>(note).unwrap().0, NO_MAIN_NOTE);
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::Flex
    );
    assert!(schedule_rows(&app, list).is_empty());
}

#[test]
fn ages_advance_while_no_expanded_schedule_runs() {
    let mut app = test_app();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        100,
    )));
    add_game(&mut app);
    app.add_systems(
        bevy_app::Startup,
        IntoSystem::into_system(show).with_name("my_game::setup"),
    );
    let list = spawn_list(&mut app);
    app.update();
    sync(&mut app);
    let row = schedule_row(&app, list, "Startup");
    expand(&mut app, row);
    for _ in 0..40 {
        app.update();
    }
    sync(&mut app);
    let setup = system_row(&app, row, "setup");
    let first = shown_of(&app, setup).age.unwrap();
    for _ in 0..20 {
        app.update();
    }
    sync(&mut app);
    let second = shown_of(&app, setup).age.unwrap();
    assert!(first.starts_with("ran ") && second.starts_with("ran "));
    assert_ne!(first, second);
    assert!(tooltip_of(&app, setup).contains(&format!("Last run: {}", &second[4..])));
}

#[test]
fn a_newly_expanded_schedule_shows_the_ages_of_the_last_read() {
    let (mut app, list) = game_app();
    app.world_mut().resource_mut::<Gate>().0 = true;
    app.update();
    app.world_mut().resource_mut::<Gate>().0 = false;
    sync(&mut app);
    let row = update_row(&mut app, list);
    let celebrate = shown_of(&app, system_row(&app, row, "celebrate"));
    assert_eq!(celebrate.age, None);
    assert!(celebrate.last_run.unwrap().ends_with("frames ago"));
}

#[test]
fn sync_points_show_no_age() {
    let (mut app, list) = game_app();
    app.add_systems(
        Update,
        (
            IntoSystem::into_system(|mut commands: Commands| {
                commands.spawn_empty();
            })
            .with_name("my_game::spawn"),
            IntoSystem::into_system(show).with_name("my_game::look"),
        )
            .chain(),
    );
    filter_of(&mut app, list).hide_engine = false;
    sync(&mut app);
    let row = update_row(&mut app, list);
    sync(&mut app);
    let sync_point = system_row(&app, row, "apply_deferred");
    let shown = shown_of(&app, sync_point);
    assert_eq!((shown.age, shown.last_run), (None, None));
    assert!(!tooltip_of(&app, sync_point).contains("Last run"));
    assert!(shown_of(&app, system_row(&app, row, "spawn"))
        .last_run
        .is_some());
}

#[test]
fn an_expanded_system_stays_expanded_when_a_system_is_added_before_it() {
    let (mut app, list) = game_app();
    let row = update_row(&mut app, list);
    let spend = system_row(&app, row, "spend");
    expand(&mut app, spend);
    let key = key_in_update(&app, "spend");
    let position = shown_of(&app, spend).position;
    app.add_systems(
        Update,
        (
            IntoSystem::into_system(show).with_name("my_game::first"),
            IntoSystem::into_system(show).with_name("my_game::second"),
        ),
    );
    app.update();
    sync(&mut app);
    let expanded: Vec<SystemKey> = system_rows(&app, row)
        .into_iter()
        .filter(|row| app.world().get::<Expanded>(*row).is_some())
        .map(|row| app.world().get::<InspectorSystemRow>(row).unwrap().system)
        .collect();
    assert_eq!(expanded, [key]);
    let spend = system_row(&app, row, "spend");
    assert!(app.world().get::<Expanded>(spend).is_some());
    assert_eq!(conflict_rows(&app, spend).len(), 4);
    let moved = shown_of(&app, spend).position;
    assert!(moved >= position);
}

mod first_game {
    #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
    pub struct Phase;
}

mod second_game {
    #[derive(bevy_ecs::schedule::ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
    pub struct Phase;
}

#[test]
fn schedules_whose_labels_print_the_same_are_told_apart() {
    let mut app = test_app();
    add_game(&mut app);
    app.add_systems(
        first_game::Phase,
        IntoSystem::into_system(show).with_name("my_game::first"),
    )
    .add_systems(
        second_game::Phase,
        IntoSystem::into_system(show).with_name("my_game::second"),
    );
    {
        let mut order = app
            .world_mut()
            .resource_mut::<bevy_app::MainScheduleOrder>();
        order.insert_after(Update, first_game::Phase);
        order.insert_after(first_game::Phase, second_game::Phase);
    }
    let list = spawn_list(&mut app);
    app.update();
    sync(&mut app);
    let names = schedule_names(&app, list);
    assert!(names.contains(&"Phase".to_string()) && names.contains(&"Phase #2".to_string()));
    let rows = schedule_rows(&app, list);
    let second_row = rows
        .into_iter()
        .find(|row| {
            app.world()
                .get::<InspectorScheduleRow>(*row)
                .unwrap()
                .schedule
                == second_game::Phase.intern()
        })
        .unwrap();
    let second = app
        .world()
        .resource::<ScheduleCatalog>()
        .get(second_game::Phase.intern())
        .unwrap()
        .record
        .systems[0]
        .key;
    let args = system_args(app.world(), second_game::Phase.intern(), second).unwrap();
    app.world_mut()
        .run_operation_with::<ShowSystem>(args)
        .unwrap();
    for _ in 0..4 {
        app.update();
    }
    assert_eq!(system_names(&app, second_row), ["second"]);
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(system_row(&app, second_row, "second"))
    );
}

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Later;

#[test]
fn a_schedule_removed_and_added_again_is_read_again() {
    let (mut app, list) = game_app();
    filter_of(&mut app, list).query = "Later".into();
    app.add_systems(
        Later,
        IntoSystem::into_system(show).with_name("my_game::old"),
    );
    app.world_mut().run_schedule(Later);
    sync(&mut app);
    let row = schedule_row(&app, list, "Later");
    assert_eq!(system_names(&app, row), ["old"]);

    let world = app.world_mut();
    let mut schedules = world.resource_mut::<Schedules>();
    schedules.remove(Later);
    let mut replacement = Schedule::new(Later);
    replacement.add_systems(IntoSystem::into_system(show).with_name("my_game::new"));
    schedules.insert(replacement);
    sync(&mut app);
    assert!(!schedule_names(&app, list).contains(&"Later".to_string()));
    assert!(counts(&app, list).not_run > 0);

    app.world_mut().run_schedule(Later);
    sync(&mut app);
    let row = schedule_row(&app, list, "Later");
    assert_eq!(system_names(&app, row), ["new"]);
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note_and_no_rows() {
    let (mut app, list) = game_app();
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let note = descendant_with::<ScheduleListNote>(app.world(), body).unwrap();
    assert!(!schedule_rows(&app, list).is_empty());
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::None
    );

    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    sync(&mut app);
    assert!(schedule_rows(&app, list).is_empty());
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::Flex
    );
    assert_eq!(app.world().get::<Text>(note).unwrap().0, LOCAL_ONLY_NOTE);
}

/// Opens the schedule list in the current presentation of `app` and returns it after a refresh,
/// checking that its rows and count line are built.
pub(crate) fn opened_list(app: &mut App) -> Entity {
    add_game(app);
    app.world_mut()
        .trigger(crate::OpenInspectorPanel::new(InspectorPanels::SCHEDULES));
    app.update();
    sync(app);
    let world = app.world_mut();
    let list = world
        .query_filtered::<Entity, With<InspectorScheduleList>>()
        .single(world)
        .unwrap();
    assert!(schedule_names(app, list).contains(&"Update".to_string()));
    assert_eq!(count_line(app, list), counts(app, list).to_string());
    list
}

#[test]
fn the_panel_shows_in_the_overlay_and_its_controls_follow_the_filter() {
    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorSchedulesPlugin);
    crate::overlay::tests::press(&mut app);
    let list = opened_list(&mut app);
    let world = app.world_mut();
    let engine = world
        .query_filtered::<Entity, With<ScheduleListEngineToggle>>()
        .single(world)
        .unwrap();
    let conflicts = world
        .query_filtered::<Entity, With<ScheduleListConflictsToggle>>()
        .single(world)
        .unwrap();
    assert!(world.entity(engine).contains::<Checked>());
    assert!(!world.entity(conflicts).contains::<Checked>());

    world.trigger(ValueChange {
        source: conflicts,
        value: true,
        is_final: true,
    });
    app.update();
    assert!(
        app.world()
            .get::<ScheduleListFilter>(list)
            .unwrap()
            .conflicts_only
    );
    assert!(app.world().entity(conflicts).contains::<Checked>());
    let row = schedule_row(&app, list, "Update");
    assert!(app.world().get::<Expanded>(row).is_some());

    filter_of(&mut app, list).hide_engine = false;
    app.update();
    assert!(!app.world().entity(engine).contains::<Checked>());
}

#[cfg(feature = "remote")]
#[test]
fn the_inspectors_remote_sync_conflicts_with_no_system() {
    let (app, _) = game_app();
    let catalog = app.world().resource::<ScheduleCatalog>();
    for cached in catalog.schedules.values() {
        let record = &cached.record;
        for conflict in &record.conflicts {
            for index in [conflict.first, conflict.second] {
                let path = &record.systems[index].path;
                assert!(
                    !path.ends_with("::sync_remote_sources")
                        && !path.ends_with("::sync_remote_worlds"),
                    "{path} conflicts"
                );
            }
        }
    }
}
