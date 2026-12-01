use super::*;
use crate::details_panel::{
    entity_section::SECTION_KEY,
    sync::{InspectorDetailsSize, SIZE_SHRINK},
    tick_log::TickAge,
    ticks::{
        age_colors, ages_node, ages_shown, header_marked, header_of, marked_paths, name_color,
        AddedField, ChangedField, ClockAge, CompactAge, AGE_TOKENS, WRITTEN_NOTE,
    },
};
use bevy_app::Update;
use bevy_camera::visibility::Visibility;
use bevy_ecs::{change_detection::DetectChangesMut, system::Local};
use bevy_feathers::{
    controls::{FeathersTooltip, FeathersTooltipContent, FeathersTooltipPlugin},
    theme::{ThemeTextColor, ThemeToken},
    tokens,
};
use bevy_scene::WorldSceneExt;
use bevy_time::TimeUpdateStrategy;
use bevy_ui_widgets::{popover::PopoverAnchor, ShowTooltip, Tooltip};

fn ages(app: &App, component: &str) -> Option<String> {
    ages_shown(app.world(), component)
}

fn colors(app: &App, component: &str) -> Option<(ThemeToken, ThemeToken)> {
    age_colors(app.world(), component)
}

fn dim() -> ThemeToken {
    AGE_TOKENS.0
}

fn accent() -> ThemeToken {
    AGE_TOKENS.1
}

fn tooltip_text(app: &App, component: &str) -> Option<String> {
    let header = header_of(app.world(), component)?;
    Some(app.world().get::<Tooltip>(header)?.text.clone())
}

fn texts_under(world: &World, root: Entity) -> Vec<(String, Option<ThemeToken>)> {
    let mut found = Vec::new();
    let mut stack = alloc::vec![root];
    while let Some(entity) = stack.pop() {
        if let Some(text) = world.get::<Text>(entity) {
            let color = world
                .get::<ThemeTextColor>(entity)
                .map(|color| color.0.clone());
            found.push((text.0.clone(), color));
        }
        if let Some(children) = world.get::<Children>(entity) {
            stack.extend(children.iter().rev());
        }
    }
    found
}

/// The texts of the rich tooltip content of `component`, in order, with their colors.
fn tooltip_rows(app: &mut App, component: &str) -> Vec<(String, Option<ThemeToken>)> {
    let header = header_of(app.world(), component).unwrap();
    let content = app
        .world()
        .get::<FeathersTooltipContent>(header)
        .unwrap()
        .clone();
    let roots = app.world_mut().spawn_scene_list((content.0)()).unwrap();
    let rows = roots
        .iter()
        .flat_map(|root| texts_under(app.world(), *root))
        .collect();
    for root in roots {
        app.world_mut().entity_mut(root).despawn();
    }
    rows
}

fn row_texts(rows: &[(String, Option<ThemeToken>)]) -> Vec<&str> {
    rows.iter().map(|(text, _)| text.as_str()).collect()
}

fn ticks_of<C: Component>(app: &App, entity: Entity) -> (u32, u32) {
    let id = app.world().component_id::<C>().unwrap();
    let ticks = app
        .world()
        .entity(entity)
        .get_change_ticks_by_id(id)
        .unwrap();
    (ticks.added.get(), ticks.changed.get())
}

fn timed_app(step: Duration) -> App {
    let mut app = test_app();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(step));
    app
}

fn run(app: &mut App, frames: usize) {
    for _ in 0..frames {
        app.update();
    }
}

fn marked(app: &App, component: &str) -> bool {
    header_marked(app.world(), component)
}

fn marked_rows(app: &App, component: &str) -> Vec<String> {
    marked_paths(app.world(), component)
}

fn speed_up(mut motions: Query<&mut Motion>) {
    for mut motion in &mut motions {
        motion.speed += 1.0;
    }
}

fn motion_app() -> (App, Entity) {
    let mut app = test_app();
    app.register_type::<Motion>();
    app.add_systems(Update, speed_up);
    let entity = inspect(&mut app, (Subject::default(), Motion::default()));
    (app, entity)
}

fn timed_motion_app() -> (App, Entity) {
    let mut app = timed_app(Duration::from_secs(1));
    app.register_type::<Motion>();
    app.add_systems(Update, speed_up);
    app.update();
    let entity = inspect(&mut app, (Subject::default(), Motion::default()));
    run(&mut app, 5);
    (app, entity)
}

fn collapse(app: &mut App, component: &str) {
    app.world_mut()
        .resource_mut::<DetailsCollapsed>()
        .toggled
        .insert(component.into());
}

const SECOND: Duration = Duration::from_secs(1);

fn compact(age: TickAge) -> String {
    format!("{}", CompactAge(age))
}

fn clock(age: TickAge) -> String {
    format!("{}", ClockAge(age))
}

#[test]
fn the_changed_age_reads_in_frames_within_the_frame_window() {
    assert_eq!(compact(TickAge::ThisFrame), "0f");
    assert_eq!(compact(TickAge::Frames(1, SECOND)), "1f");
    assert_eq!(compact(TickAge::Frames(31, SECOND)), "31f");
}

#[test]
fn the_changed_age_reads_in_its_largest_units_past_the_frame_window() {
    let ago = |millis: u64| compact(TickAge::Ago(Duration::from_millis(millis)));

    assert_eq!(ago(0), "0ms");
    assert_eq!(ago(840), "840ms");
    assert_eq!(ago(999), "999ms");
    assert_eq!(ago(1_000), "1.0s");
    assert_eq!(ago(3_490), "3.4s");
    assert_eq!(ago(9_999), "9.9s");
    assert_eq!(ago(10_000), "10s");
    assert_eq!(ago(42_900), "42s");
    assert_eq!(ago(59_999), "59s");
    assert_eq!(ago(60_000), "1m00s");
    assert_eq!(ago(134_000), "2m14s");
    assert_eq!(ago(3_599_999), "59m59s");
    assert_eq!(ago(3_600_000), "1h00m");
    assert_eq!(ago(11_100_000), "3h05m");
    assert_eq!(ago(86_399_999), "23h59m");
    assert_eq!(ago(86_400_000), "1d00h");
    assert_eq!(ago(198_000_000), "2d07h");
}

#[test]
fn the_changed_age_stays_within_six_characters() {
    let longest = [
        TickAge::Frames(31, SECOND),
        TickAge::Ago(Duration::from_millis(999)),
        TickAge::Ago(Duration::from_millis(9_999)),
        TickAge::Ago(Duration::from_secs(3_599)),
        TickAge::Ago(Duration::from_secs(86_399)),
        TickAge::Ago(Duration::from_secs(99 * 86_400 + 86_399)),
    ];
    for age in longest {
        assert!(compact(age).len() <= 6, "{}", compact(age));
    }
}

#[test]
fn the_added_age_reads_as_a_clock_whose_hours_pass_a_day() {
    assert_eq!(clock(TickAge::ThisFrame), "00:00:00");
    assert_eq!(
        clock(TickAge::Frames(7, Duration::from_millis(1_900))),
        "00:00:01"
    );
    assert_eq!(clock(TickAge::Ago(Duration::from_secs(213))), "00:03:33");
    assert_eq!(
        clock(TickAge::Ago(Duration::from_secs(25 * 3600 + 61))),
        "25:01:01"
    );
    assert_eq!(
        clock(TickAge::Ago(Duration::from_secs(123 * 3600 + 4 * 60 + 5))),
        "123:04:05"
    );
}

#[test]
fn an_age_the_log_no_longer_covers_starts_with_the_history_lost_marker() {
    let lost = TickAge::Over(Duration::from_secs(9 * 3600 + 41 * 60));

    assert_eq!(format!("{}", AddedField(Some(lost))), "+>09:41:00");
    assert_eq!(format!("{}", ChangedField(Some(lost))), "~>9h41m");
}

#[test]
fn the_header_parts_start_with_their_markers_and_are_empty_without_an_age() {
    let age = TickAge::Ago(Duration::from_secs(22));

    assert_eq!(format!("{}", AddedField(Some(age))), "+00:00:22");
    assert_eq!(format!("{}", ChangedField(Some(age))), "~22s");
    assert_eq!(format!("{}", AddedField(None)), "");
    assert_eq!(format!("{}", ChangedField(None)), "");
}

#[test]
fn an_untouched_component_shows_only_its_added_age_dimmed() {
    let (app, _) = timed_motion_app();

    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:06")
    );
    assert_eq!(colors(&app, Subject::type_path()), Some((dim(), dim())));
}

#[test]
fn a_component_written_every_frame_reads_this_frame_in_the_accent_color() {
    let (app, _) = timed_motion_app();

    assert_eq!(
        ages(&app, Motion::type_path()).as_deref(),
        Some("+00:00:06 / ~0f")
    );
    assert_eq!(colors(&app, Motion::type_path()), Some((dim(), accent())));
}

#[test]
fn a_collapsed_card_shows_its_ages_on_the_header() {
    let mut app = timed_app(Duration::from_secs(1));
    app.register_type::<Motion>();
    app.add_systems(Update, speed_up);
    collapse(&mut app, Motion::type_path());
    app.update();
    inspect(&mut app, Motion::default());
    run(&mut app, 2);

    assert_eq!(
        ages(&app, Motion::type_path()).as_deref(),
        Some("+00:00:03 / ~0f")
    );
    assert!(marked(&app, Motion::type_path()));
}

#[test]
fn an_expanded_card_has_no_ticks_lines_in_its_body() {
    let (app, _) = timed_motion_app();
    let world = app.world();

    for component in [Subject::type_path(), Motion::type_path()] {
        let group = world.resource::<DetailsIndex>().group(component).unwrap();
        let children = world.get::<Children>(group).unwrap();
        assert_eq!(children.len(), 2);
        let body = descendant_with::<InspectorDetailsFields>(world, group).unwrap();
        assert!(texts_under(world, body)
            .iter()
            .all(|(text, _)| !text.contains("tick") && !text.contains("ago")));
    }
}

#[test]
fn the_ages_grow_in_frames_and_then_in_time() {
    let mut app = timed_app(Duration::from_secs(1));
    app.update();
    inspect(&mut app, Subject::default());
    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:01")
    );

    run(&mut app, 10);
    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:11")
    );

    run(&mut app, 30);
    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:40")
    );
}

#[test]
fn a_component_written_once_reads_the_frames_since_the_write_at_a_later_refresh() {
    fn write_on_third_run(mut runs: Local<u32>, mut motions: Query<&mut Motion>) {
        *runs += 1;
        if *runs == 3 {
            for mut motion in &mut motions {
                motion.speed += 1.0;
            }
        }
    }

    let mut app = timed_app(Duration::from_millis(100));
    app.register_type::<Motion>();
    app.add_systems(Update, write_on_third_run);
    app.update();
    inspect(&mut app, Motion::default());
    app.update();
    run(&mut app, 4);

    refresh(&mut app);

    assert_eq!(
        ages(&app, Motion::type_path()).as_deref(),
        Some("+00:00:00 / ~5f")
    );
    assert_eq!(
        tooltip_text(&app, Motion::type_path())
            .unwrap()
            .lines()
            .map(|line| line.split(',').next().unwrap())
            .collect::<Vec<_>>(),
        ["Added 7 frames ago", "Changed 5 frames ago"]
    );
}

#[test]
fn an_entity_inspected_long_after_it_was_spawned_shows_hours_and_minutes() {
    let mut app = timed_app(Duration::from_secs(60));
    app.update();
    let entity = app.world_mut().spawn(Subject::default()).id();
    run(&mut app, 70);

    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    select(
        &mut app,
        Some(InspectableEntity::new(entity, InspectorSource::Local)),
    );

    let shown = ages(&app, Subject::type_path()).unwrap();
    assert!(shown.starts_with("+01:10:"), "{shown}");
}

#[test]
fn a_component_added_before_the_first_frame_dates_from_app_start() {
    let mut app = timed_app(Duration::from_secs(60));
    inspect(&mut app, Subject::default());

    run(&mut app, 3);

    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:03:00")
    );
}

#[test]
fn without_real_time_the_header_shows_no_ages_and_the_tooltip_shows_the_ticks() {
    let mut app = untimed_app();
    let entity = inspect(&mut app, Subject::default());

    let (added, changed) = ticks_of::<Subject>(&app, entity);
    assert_eq!(ages(&app, Subject::type_path()).as_deref(), Some(""));
    assert_eq!(
        tooltip_text(&app, Subject::type_path()),
        Some(format!("Added at tick {added}\nChanged at tick {changed}"))
    );
}

#[test]
fn the_tooltip_matches_the_header_and_carries_the_raw_ticks() {
    let (mut app, entity) = timed_motion_app();

    let (added, changed) = ticks_of::<Motion>(&app, entity);
    assert_eq!(
        tooltip_text(&app, Motion::type_path()),
        Some(format!(
            "Added 6 frames ago, tick {added}\nChanged this frame, tick {changed}\n{WRITTEN_NOTE}"
        ))
    );
    let rows = tooltip_rows(&mut app, Motion::type_path());
    let (added, changed) = (format!("tick {added}"), format!("tick {changed}"));
    assert_eq!(
        row_texts(&rows),
        [
            "Added",
            "6 frames ago",
            &added,
            "Changed",
            "this frame",
            &changed,
            WRITTEN_NOTE
        ]
    );
    let dimmed: Vec<&str> = rows
        .iter()
        .filter(|(_, color)| *color == Some(tokens::TEXT_DIM))
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(dimmed, [&added, &changed, WRITTEN_NOTE]);

    let (added, changed) = ticks_of::<Subject>(&app, entity);
    assert_eq!(
        row_texts(&tooltip_rows(&mut app, Subject::type_path())),
        [
            "Added",
            "6 frames ago",
            &format!("tick {added}"),
            "Changed",
            "6 frames ago",
            &format!("tick {changed}"),
        ]
    );
}

#[test]
fn a_shown_tooltip_follows_the_refreshes() {
    let mut app = timed_app(Duration::from_secs(1));
    app.add_plugins(FeathersTooltipPlugin);
    app.update();
    let entity = inspect(&mut app, Subject::default());
    let header = header_of(app.world(), Subject::type_path()).unwrap();
    app.world_mut().trigger(ShowTooltip {
        entity: header,
        anchor: PopoverAnchor::Entity(header),
    });
    app.update();
    let popup = |app: &mut App| {
        let mut popups = app
            .world_mut()
            .query_filtered::<Entity, With<FeathersTooltip>>();
        let shown: Vec<Entity> = popups.iter(app.world()).collect();
        assert_eq!(shown.len(), 1);
        shown[0]
    };
    let shown = popup(&mut app);
    let texts = |app: &App| -> Vec<String> {
        texts_under(app.world(), shown)
            .into_iter()
            .map(|(text, _)| text)
            .collect()
    };
    let (added, _) = ticks_of::<Subject>(&app, entity);
    let before = texts(&app);
    assert_eq!(before[0], "Added");
    assert_eq!(before[2], format!("tick {added}"));
    assert_eq!(before[5], format!("tick {added}"));

    app.world_mut().get_mut::<Subject>(entity).unwrap().scale = 2.0;
    app.update();
    app.update();

    assert_eq!(popup(&mut app), shown);
    let (_, changed) = ticks_of::<Subject>(&app, entity);
    assert_ne!(changed, added);
    let after = texts(&app);
    assert_eq!(after[2], format!("tick {added}"));
    assert_eq!(after[5], format!("tick {changed}"));
    assert_ne!(after[1], before[1]);
}

#[test]
fn the_ages_tooltip_shows_on_hover_only() {
    let (app, _) = timed_motion_app();
    let header = header_of(app.world(), Motion::type_path()).unwrap();

    assert!(!app.world().get::<Tooltip>(header).unwrap().show_on_focus);
}

#[test]
fn a_long_name_is_clipped_then_the_size_before_the_ages_field() {
    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    struct MeshMaterialWithAnUnusuallyLongComponentName;

    let mut app = timed_app(Duration::from_secs(1));
    app.register_type::<MeshMaterialWithAnUnusuallyLongComponentName>();
    inspect(&mut app, MeshMaterialWithAnUnusuallyLongComponentName);
    let component = MeshMaterialWithAnUnusuallyLongComponentName::type_path();
    let world = app.world();
    let group = world.resource::<DetailsIndex>().group(component).unwrap();
    let node = |entity: Entity| world.get::<Node>(entity).unwrap();
    let parent = |entity: Entity| world.get::<ChildOf>(entity).unwrap().parent();

    let name =
        descendant_with::<crate::details_panel::sync::InspectorDetailsName>(world, group).unwrap();
    let name_slot = node(parent(name));
    assert_eq!(node(name).flex_shrink, 0.0);
    assert_eq!(name_slot.min_width, px(0));
    assert_eq!(name_slot.flex_shrink, 1.0);
    assert_eq!(name_slot.overflow, Overflow::clip());

    let size = node(descendant_with::<InspectorDetailsSize>(world, group).unwrap());
    assert_eq!(size.min_width, px(0));
    assert!(size.flex_shrink > 0.0 && size.flex_shrink == SIZE_SHRINK);
    assert!(SIZE_SHRINK < name_slot.flex_shrink / 100.0);
    assert_eq!(size.overflow, Overflow::clip());

    let ages = ages_node(world, component).unwrap();
    assert_eq!(node(ages).flex_shrink, 0.0);
    for part in world.get::<Children>(ages).unwrap().iter() {
        assert_eq!(node(*part).flex_shrink, 0.0);
    }
}

#[test]
fn a_component_written_every_frame_stays_marked() {
    let (mut app, _) = motion_app();
    assert!(!marked(&app, Motion::type_path()));

    for _ in 0..3 {
        refresh(&mut app);
        assert!(marked(&app, Motion::type_path()));
        assert_eq!(marked_rows(&app, Motion::type_path()), ["speed"]);
    }
}

#[test]
fn an_idle_component_is_not_marked() {
    let (mut app, _) = motion_app();
    settle(&mut app);

    assert!(marked(&app, Motion::type_path()));
    assert!(!marked(&app, Subject::type_path()));
}

#[test]
fn the_marks_clear_after_a_refresh_without_a_write() {
    let mut app = test_app();
    let entity = inspect(&mut app, Subject::default());

    app.world_mut().get_mut::<Subject>(entity).unwrap().scale = 2.0;
    refresh(&mut app);
    assert!(marked(&app, Subject::type_path()));
    assert_eq!(marked_rows(&app, Subject::type_path()), ["scale"]);

    refresh(&mut app);
    assert!(!marked(&app, Subject::type_path()));
    assert!(marked_rows(&app, Subject::type_path()).is_empty());
}

#[test]
fn only_the_rows_of_the_changed_fields_are_marked() {
    let mut app = test_app();
    let entity = inspect(&mut app, Subject::default());

    let mut subject = app.world_mut().get_mut::<Subject>(entity).unwrap();
    subject.enabled = true;
    subject.nested.depth = 3;
    refresh(&mut app);

    assert_eq!(
        marked_rows(&app, Subject::type_path()),
        ["enabled", "nested.depth"]
    );
}

#[test]
fn a_changed_variant_marks_its_row() {
    let mut app = test_app();
    let entity = inspect(&mut app, Subject::default());

    app.world_mut().get_mut::<Subject>(entity).unwrap().mode = Mode::Running;
    refresh(&mut app);

    assert!(marked(&app, Subject::type_path()));
    assert_eq!(marked_rows(&app, Subject::type_path()), ["mode"]);
}

#[test]
fn a_changed_vector_axis_marks_the_vector_row() {
    let mut app = test_app();
    app.register_type::<Motion>();
    let entity = inspect(&mut app, Motion::default());

    app.world_mut()
        .get_mut::<Motion>(entity)
        .unwrap()
        .velocity
        .y = 1.0;
    refresh(&mut app);

    let marked = marked_rows(&app, Motion::type_path());
    assert!(marked.contains(&"velocity.y".to_string()));
    assert!(!marked.contains(&"speed".to_string()));
}

#[test]
fn a_write_that_keeps_every_value_marks_only_the_header() {
    let mut app = test_app();
    let entity = inspect(&mut app, Subject::default());

    app.world_mut()
        .get_mut::<Subject>(entity)
        .unwrap()
        .set_changed();
    refresh(&mut app);

    assert!(marked(&app, Subject::type_path()));
    assert!(marked_rows(&app, Subject::type_path()).is_empty());
}

#[test]
fn a_written_component_keeps_the_color_of_its_name() {
    let mut app = test_app();
    let entity = inspect(&mut app, Subject::default());
    assert_eq!(
        name_color(app.world(), Subject::type_path()),
        Some(tokens::LISTROW_TEXT)
    );

    app.world_mut().get_mut::<Subject>(entity).unwrap().scale = 2.0;
    refresh(&mut app);

    assert!(marked(&app, Subject::type_path()));
    assert_eq!(
        name_color(app.world(), Subject::type_path()),
        Some(tokens::LISTROW_TEXT)
    );
}

#[test]
fn an_edit_made_through_the_panel_marks_nothing_but_updates_the_changed_age() {
    let mut app = timed_app(Duration::from_secs(1));
    app.insert_resource(InspectorSources::local());
    app.update();
    let entity = inspect(&mut app, Subject::default());
    run(&mut app, 3);
    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:04")
    );

    edit(&mut app, entity, "scale", float(4.0));
    refresh(&mut app);

    assert_eq!(app.world().get::<Subject>(entity).unwrap().scale, 4.0);
    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:05 / ~1f")
    );
    assert_eq!(colors(&app, Subject::type_path()), Some((dim(), dim())));
    let (_, changed) = ticks_of::<Subject>(&app, entity);
    assert!(tooltip_text(&app, Subject::type_path())
        .unwrap()
        .ends_with(&format!("Changed 1 frame ago, tick {changed}")));
    assert!(!marked(&app, Subject::type_path()));
    assert!(marked_rows(&app, Subject::type_path()).is_empty());
}

#[test]
fn an_app_write_after_a_panel_edit_is_marked() {
    let mut app = test_app();
    app.insert_resource(InspectorSources::local());
    let entity = inspect(&mut app, Subject::default());

    edit(&mut app, entity, "scale", float(4.0));
    app.update();
    app.world_mut().get_mut::<Subject>(entity).unwrap().scale = 5.0;
    refresh(&mut app);

    assert!(marked(&app, Subject::type_path()));
    assert_eq!(marked_rows(&app, Subject::type_path()), ["scale"]);
}

#[test]
fn selecting_another_entity_does_not_mark_its_components() {
    let mut app = test_app();
    inspect(&mut app, Subject::default());
    let other = app.world_mut().spawn(Subject::default()).id();
    app.world_mut()
        .get_mut::<Subject>(other)
        .unwrap()
        .set_changed();

    select(
        &mut app,
        Some(InspectableEntity::new(other, InspectorSource::Local)),
    );

    assert!(!marked(&app, Subject::type_path()));
    let (added, changed) = ticks_of::<Subject>(&app, other);
    let text = tooltip_text(&app, Subject::type_path()).unwrap();
    assert!(text.contains(&format!("tick {added}")));
    assert!(text.contains(&format!("tick {changed}")));
}

#[test]
fn the_entity_section_has_no_ticks_or_marks() {
    let (mut app, _) = motion_app();
    settle(&mut app);

    assert!(app
        .world()
        .resource::<DetailsIndex>()
        .group(SECTION_KEY)
        .is_some());
    assert_eq!(ages(&app, SECTION_KEY), None);
    let header = header_of(app.world(), SECTION_KEY).unwrap();
    assert!(app.world().get::<Tooltip>(header).is_none());
    assert!(!marked(&app, SECTION_KEY));
}

#[test]
fn a_resource_written_between_refreshes_is_marked() {
    #[derive(Resource, Reflect, Default)]
    #[reflect(Resource)]
    struct Gauge {
        level: f32,
    }

    let mut app = test_app();
    app.register_type::<Gauge>();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    app.init_resource::<Gauge>();
    let id = app.world().component_id::<Gauge>().unwrap();
    let gauge = app.world().resource_entities().get(id).unwrap();
    select(
        &mut app,
        Some(InspectableEntity::new(gauge, InspectorSource::Local)),
    );
    let (added, _) = ticks_of::<Gauge>(&app, gauge);
    assert!(tooltip_text(&app, Gauge::type_path())
        .unwrap()
        .contains(&format!("tick {added}")));
    assert!(!marked(&app, Gauge::type_path()));

    app.world_mut().resource_mut::<Gauge>().level = 1.0;
    refresh(&mut app);
    assert!(marked(&app, Gauge::type_path()));

    refresh(&mut app);
    assert!(!marked(&app, Gauge::type_path()));
}

#[test]
fn the_log_is_recorded_while_the_inspector_is_hidden() {
    let mut app = timed_app(Duration::from_secs(1));
    let body = app
        .world_mut()
        .spawn((InspectorUi, InspectorDetailsBody, Visibility::Hidden))
        .id();
    app.update();
    let entity = app.world_mut().spawn(Subject::default()).id();
    select(
        &mut app,
        Some(InspectableEntity::new(entity, InspectorSource::Local)),
    );
    run(&mut app, 4);
    assert_eq!(ages(&app, Subject::type_path()), None);

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();

    assert_eq!(
        ages(&app, Subject::type_path()).as_deref(),
        Some("+00:00:06")
    );
}

#[test]
fn the_entity_section_shows_how_long_ago_the_entity_was_spawned() {
    let mut app = timed_app(Duration::from_secs(1));
    app.world_mut()
        .resource_mut::<DetailsCollapsed>()
        .toggled
        .insert(SECTION_KEY.into());
    app.update();
    let entity = inspect(&mut app, Subject::default());

    run(&mut app, 3);

    let spawn_tick = app.world().entity(entity).spawn_tick().get();
    let index = app.world().resource::<DetailsIndex>();
    let widget = &index.fields[&(SECTION_KEY.into(), "spawn_tick".to_string())];
    let expected = format!("{spawn_tick} (4 frames ago)");
    assert_eq!(displayed(&widget.value), expected);
    assert!(has_text(app.world(), widget.entity, &expected));
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_selection_shows_no_ages_or_tooltip() {
    use crate::{
        remote::{world::RemoteWorlds, RemoteSource},
        WorldKind,
    };

    let mut app = test_app();
    app.world_mut().spawn((InspectorUi, InspectorDetailsBody));
    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    app.update();
    let remote = Entity::from_raw_u32(7).unwrap();
    let write = |app: &mut App, name: &str| {
        let mut worlds = app.world_mut().resource_mut::<RemoteWorlds>();
        let mirror = worlds.get_mut(WorldKind::Main);
        mirror.write(
            remote,
            crate::remote::world::TreeComponents {
                name: Some(name.to_string()),
                ..Default::default()
            },
        );
    };
    app.world_mut()
        .resource_mut::<RemoteWorlds>()
        .get_mut(WorldKind::Main)
        .spawn(remote)
        .unwrap();
    write(&mut app, "remote");
    let source = InspectorSource::Remote(RemoteSource::new("localhost", 1, WorldKind::Main));
    select(&mut app, Some(InspectableEntity::new(remote, source)));

    write(&mut app, "renamed");
    refresh(&mut app);

    let index = app.world().resource::<DetailsIndex>();
    assert!(index.group(Name::type_path()).is_some());
    assert_eq!(ages(&app, Name::type_path()), None);
    let header = header_of(app.world(), Name::type_path()).unwrap();
    assert!(app.world().get::<Tooltip>(header).is_none());
    assert!(!marked(&app, Name::type_path()));
}
