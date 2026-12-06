use super::*;
use crate::{
    diagnostics::{format_measurement, format_number, set_diagnostic_enabled},
    entity_tree::InspectorUi,
    InspectorPanelPlacement, OpenInspectorPanel,
};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_clipboard::{Clipboard, ClipboardRead};
use bevy_diagnostic::{
    Diagnostic, DiagnosticMeasurement, DiagnosticsStore, FrameTimeDiagnosticsPlugin,
    RegisterDiagnostic,
};
use bevy_ecs::lifecycle::Insert;
use bevy_ecs::resource::Resource;
use bevy_ecs::system::ResMut;
use bevy_feathers::controls::FeathersTooltipContent;
use bevy_feathers::controls::FeathersTreeItemHeader;
use bevy_math::Vec2;
use bevy_operations::{
    Operation, OperationArgs, OperationMenuItem, OperationResult, OperationsWorldExt,
    ShowOperationContextMenu,
};
use bevy_platform::time::Instant;
use bevy_ui::Val;
use bevy_ui_widgets::{
    popover::PopoverAnchor, ContextMenuRequest, DockEdge, HideTooltip, ShowTooltip, Tooltip,
};

use super::operations::{
    diagnostic_args, CopyDiagnosticPath, DiagnosticRowMenu, ToggleDiagnostic, DIAGNOSTIC_CONTEXT,
};

const FRAME_TIME: DiagnosticPath = FrameTimeDiagnosticsPlugin::FRAME_TIME;
const ENTITIES: DiagnosticPath = DiagnosticPath::const_new("entity_count");
const CPU: DiagnosticPath = DiagnosticPath::const_new("system/cpu_usage");

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorDiagnosticsPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app
}

/// A test app with `frame_time` in ms, `entity_count`, and `system/cpu_usage` in percent, none
/// measured yet, and no other diagnostic.
fn diagnostics_app() -> App {
    let mut app = test_app();
    app.insert_resource(DiagnosticsStore::default())
        .register_diagnostic(Diagnostic::new(FRAME_TIME).with_suffix("ms"))
        .register_diagnostic(Diagnostic::new(ENTITIES))
        .register_diagnostic(Diagnostic::new(CPU).with_suffix("%"));
    app
}

fn measure(app: &mut App, path: &DiagnosticPath, values: &[f64]) {
    let mut store = app.world_mut().resource_mut::<DiagnosticsStore>();
    let diagnostic = store.get_mut(path).unwrap();
    for value in values {
        diagnostic.add_measurement(DiagnosticMeasurement {
            time: Instant::now(),
            value: *value,
        });
    }
}

/// Spawns a panel body holding a count line, a note, the column titles and a list.
fn spawn_list(app: &mut App) -> Entity {
    let world = app.world_mut();
    let body = world.spawn(InspectorUi).id();
    world.spawn((DiagnosticListCount, Text::default(), ChildOf(body)));
    for marker in [false, true] {
        let mut entity = world.spawn((
            Text::default(),
            Node {
                display: Display::None,
                ..Default::default()
            },
            ChildOf(body),
        ));
        match marker {
            false => entity.insert(DiagnosticListNote),
            true => entity.insert(DiagnosticListHeader),
        };
    }
    world
        .spawn((
            InspectorDiagnosticList::default(),
            SelectedTreeItem::default(),
            ChildOf(body),
        ))
        .id()
}

fn sync(app: &mut App) {
    app.world_mut()
        .resource_mut::<DiagnosticListSync>()
        .set_dirty();
    app.update();
}

fn rows(app: &App, list: Entity) -> Vec<Entity> {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .map(|children| {
            children
                .iter()
                .copied()
                .filter(|row| app.world().get::<InspectorDiagnosticRow>(*row).is_some())
                .collect()
        })
        .unwrap_or_default()
}

fn paths(app: &App, list: Entity) -> Vec<String> {
    rows(app, list)
        .into_iter()
        .map(|row| {
            app.world()
                .get::<InspectorDiagnosticRow>(row)
                .unwrap()
                .path
                .to_string()
        })
        .collect()
}

fn row_of(app: &App, list: Entity, path: &DiagnosticPath) -> Entity {
    rows(app, list)
        .into_iter()
        .find(|row| {
            app.world()
                .get::<InspectorDiagnosticRow>(*row)
                .unwrap()
                .path
                == *path
        })
        .unwrap()
}

fn text_of<C: Component>(app: &App, root: Entity) -> String {
    let marked = descendant_with::<C>(app.world(), root).unwrap();
    let entity = descendant_with::<Text>(app.world(), marked).unwrap();
    app.world().get::<Text>(entity).unwrap().0.clone()
}

fn numbers_of(app: &App, row: Entity) -> [String; 4] {
    [
        text_of::<DiagnosticRowValue>(app, row),
        text_of::<DiagnosticRowSmoothed>(app, row),
        text_of::<DiagnosticRowMin>(app, row),
        text_of::<DiagnosticRowMax>(app, row),
    ]
}

fn color_of<C: Component>(app: &App, row: Entity) -> bevy_feathers::theme::ThemeToken {
    let marked = descendant_with::<C>(app.world(), row).unwrap();
    let entity = descendant_with::<Text>(app.world(), marked).unwrap();
    app.world().get::<ThemeTextColor>(entity).unwrap().0.clone()
}

fn bars_of(app: &App, row: Entity) -> Vec<Entity> {
    let graph = descendant_with::<DiagnosticRowGraph>(app.world(), row).unwrap();
    app.world()
        .get::<Children>(graph)
        .map(|children| children.to_vec())
        .unwrap_or_default()
}

fn heights_of(app: &App, row: Entity) -> Vec<Val> {
    bars_of(app, row)
        .into_iter()
        .map(|bar| app.world().get::<Node>(bar).unwrap().height)
        .collect()
}

fn counts(app: &App, list: Entity) -> DiagnosticListCounts {
    *app.world().get::<DiagnosticListCounts>(list).unwrap()
}

fn body_of(app: &App, list: Entity) -> Entity {
    app.world().get::<ChildOf>(list).unwrap().parent()
}

fn note_of(app: &App, list: Entity) -> Option<String> {
    let note = descendant_with::<DiagnosticListNote>(app.world(), body_of(app, list)).unwrap();
    (app.world().get::<Node>(note).unwrap().display == Display::Flex)
        .then(|| app.world().get::<Text>(note).unwrap().0.clone())
}

fn header_of(app: &App, row: Entity) -> Entity {
    descendant_with::<FeathersTreeItemHeader>(app.world(), row).unwrap()
}

#[test]
fn rows_list_each_diagnostic_sorted_by_path_with_values_and_suffixes() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[16.0, 17.5, 16.5]);
    measure(&mut app, &ENTITIES, &[1200.0, 1234.0]);
    measure(&mut app, &CPU, &[12.25]);
    sync(&mut app);

    assert_eq!(
        paths(&app, list),
        ["entity_count", "frame_time", "system/cpu_usage"]
    );
    let row = row_of(&app, list, &FRAME_TIME);
    let [value, smoothed, min, max] = numbers_of(&app, row);
    assert_eq!(value, "16.50 ms");
    assert!(smoothed.ends_with(" ms"));
    assert_eq!((min.as_str(), max.as_str()), ("16 ms", "17.50 ms"));
    let row = row_of(&app, list, &ENTITIES);
    assert_eq!(numbers_of(&app, row)[0], "1234");
    let row = row_of(&app, list, &CPU);
    assert_eq!(numbers_of(&app, row)[0], "12.25%");
    let label = descendant_with::<DiagnosticRowName>(app.world(), row).unwrap();
    assert_eq!(
        app.world().get::<InspectorRowLabel>(label).unwrap().text,
        "system/cpu_usage"
    );
    assert_eq!(counts(&app, list).to_string(), "3 diagnostics");
    assert_eq!(
        text_of::<DiagnosticListCount>(&app, body_of(&app, list)),
        "3 diagnostics"
    );
    let header = descendant_with::<DiagnosticListHeader>(app.world(), body_of(&app, list));
    assert_eq!(
        app.world().get::<Node>(header.unwrap()).unwrap().display,
        Display::Flex
    );
}

#[test]
fn numbers_stay_within_six_digits_and_round_into_the_right_band() {
    let cases: &[(f64, &str)] = &[
        (0.0, "0"),
        (-0.0, "0"),
        (60.0, "60"),
        (-60.0, "-60"),
        (16.6666, "16.67"),
        (-16.6666, "-16.67"),
        (144.44, "144.4"),
        (12345.6, "12346"),
        (999999.0, "999999"),
        (999999.4, "999999"),
        (999999.6, "1.00e6"),
        (1234567.0, "1.23e6"),
        (-1234567.0, "-1.23e6"),
        (2.5e9, "2.50e9"),
        (999.96, "1000"),
        (-999.96, "-1000"),
        (99.996, "100.0"),
        (-99.996, "-100.0"),
        (0.99996, "1.00"),
        (0.123456, "0.123"),
        (0.009999, "0.010"),
        (-0.009999, "-0.010"),
        (0.0049, "4.90e-3"),
        (0.0001234, "1.23e-4"),
        (-0.0001234, "-1.23e-4"),
        (f64::NAN, "-"),
        (f64::INFINITY, "inf"),
        (f64::NEG_INFINITY, "-inf"),
    ];
    for (value, text) in cases {
        assert_eq!(format_number(*value), *text, "{value}");
        assert!(
            text.chars().filter(char::is_ascii_digit).count() <= 6,
            "{text}"
        );
    }
    assert_eq!(format_measurement(Some(4.5), "GiB"), "4.50 GiB");
    assert_eq!(format_measurement(Some(3.0), " slabs"), "3 slabs");
    assert_eq!(format_measurement(Some(50.5), "%"), "50.50%");
    assert_eq!(format_measurement(Some(f64::INFINITY), "ms"), "inf ms");
    assert_eq!(format_measurement(Some(f64::NAN), "ms"), "-");
    assert_eq!(format_measurement(None, "ms"), "-");
}

#[test]
fn the_graph_draws_the_latest_values_scaled_to_the_rows_min_and_max() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0, 20.0, 15.0]);
    sync(&mut app);

    let row = row_of(&app, list, &FRAME_TIME);
    let heights = heights_of(&app, row);
    assert_eq!(heights.len(), GRAPH_SAMPLES);
    assert!(heights[..GRAPH_SAMPLES - 3]
        .iter()
        .all(|height| *height == percent(0)));
    assert_eq!(
        heights[GRAPH_SAMPLES - 3..],
        [percent(8), percent(100), percent(54)]
    );

    let values: Vec<f64> = (0..100).map(f64::from).collect();
    measure(&mut app, &ENTITIES, &values);
    sync(&mut app);
    let row = row_of(&app, list, &ENTITIES);
    let heights = heights_of(&app, row);
    assert_eq!(heights.len(), GRAPH_SAMPLES);
    assert!(heights.iter().all(|height| *height != percent(0)));
    assert_eq!(heights[GRAPH_SAMPLES - 1], percent(100));
}

#[test]
fn a_refresh_keeps_the_row_and_bar_entities_and_follows_new_measurements() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0, 20.0]);
    sync(&mut app);
    let row = row_of(&app, list, &FRAME_TIME);
    let bars = bars_of(&app, row);

    measure(&mut app, &FRAME_TIME, &[30.0]);
    app.update();
    assert_eq!(numbers_of(&app, row)[0], "20 ms");

    sync(&mut app);
    assert_eq!(row_of(&app, list, &FRAME_TIME), row);
    assert_eq!(bars_of(&app, row), bars);
    assert_eq!(numbers_of(&app, row)[0], "30 ms");
    assert_eq!(numbers_of(&app, row)[3], "30 ms");
}

#[test]
fn a_disabled_or_unmeasured_diagnostic_reads_dim_with_dashes_and_no_graph() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0, 20.0]);
    sync(&mut app);

    let unmeasured = row_of(&app, list, &ENTITIES);
    assert_eq!(numbers_of(&app, unmeasured), ["-", "-", "-", "-"]);
    assert_eq!(
        color_of::<DiagnosticRowName>(&app, unmeasured),
        tokens::LISTROW_TEXT_DISABLED
    );
    assert_eq!(
        color_of::<DiagnosticRowValue>(&app, unmeasured),
        tokens::LISTROW_TEXT_DISABLED
    );

    let row = row_of(&app, list, &FRAME_TIME);
    assert_eq!(
        color_of::<DiagnosticRowName>(&app, row),
        tokens::LISTROW_TEXT
    );
    set_diagnostic_enabled(app.world_mut(), &FRAME_TIME, false);
    sync(&mut app);
    assert_eq!(numbers_of(&app, row), ["-", "-", "-", "-"]);
    assert_eq!(
        color_of::<DiagnosticRowMax>(&app, row),
        tokens::LISTROW_TEXT_DISABLED
    );
    assert!(bars_of(&app, row).is_empty());
    assert!(bars_of(&app, unmeasured).is_empty());
    assert_eq!(counts(&app, list).to_string(), "3 diagnostics, 1 disabled");
}

#[test]
fn the_filter_matches_paths_fuzzily_and_the_count_line_counts_the_rest() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    sync(&mut app);

    app.world_mut()
        .get_mut::<DiagnosticListFilter>(list)
        .unwrap()
        .query = "cpu".into();
    app.update();
    assert_eq!(paths(&app, list), ["system/cpu_usage"]);
    assert_eq!(
        text_of::<DiagnosticListCount>(&app, body_of(&app, list)),
        "1 diagnostic, 2 filtered"
    );
    let label = descendant_with::<DiagnosticRowName>(app.world(), row_of(&app, list, &CPU));
    assert_eq!(
        app.world()
            .get::<InspectorRowLabel>(label.unwrap())
            .unwrap()
            .matched,
        [7, 8, 9]
    );

    app.world_mut()
        .get_mut::<DiagnosticListFilter>(list)
        .unwrap()
        .query = "zzz".into();
    app.update();
    assert!(paths(&app, list).is_empty());
    let header = descendant_with::<DiagnosticListHeader>(app.world(), body_of(&app, list));
    assert_eq!(
        app.world().get::<Node>(header.unwrap()).unwrap().display,
        Display::None
    );
}

#[test]
fn rows_past_the_limit_are_counted_as_more() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    app.world_mut()
        .get_mut::<InspectorDiagnosticList>(list)
        .unwrap()
        .max_rows = 2;
    sync(&mut app);
    assert_eq!(paths(&app, list), ["entity_count", "frame_time"]);
    assert_eq!(counts(&app, list).to_string(), "2 diagnostics, 1 more");
}

#[test]
fn an_app_without_frame_time_shows_the_note_and_gains_no_diagnostics() {
    let mut app = test_app();
    app.world_mut().remove_resource::<DiagnosticsStore>();
    let list = spawn_list(&mut app);
    sync(&mut app);
    sync(&mut app);

    assert_eq!(note_of(&app, list).as_deref(), Some(NO_FRAME_TIME_NOTE));
    assert!(paths(&app, list).is_empty());
    assert!(!app.world().contains_resource::<DiagnosticsStore>());
    assert!(!app.is_plugin_added::<FrameTimeDiagnosticsPlugin>());

    app.insert_resource(DiagnosticsStore::default())
        .register_diagnostic(Diagnostic::new(ENTITIES));
    sync(&mut app);
    assert_eq!(note_of(&app, list).as_deref(), Some(NO_FRAME_TIME_NOTE));
    assert_eq!(paths(&app, list), ["entity_count"]);
    app.register_diagnostic(Diagnostic::new(FRAME_TIME));
    sync(&mut app);
    assert_eq!(note_of(&app, list), None);
    assert_eq!(paths(&app, list), ["entity_count", "frame_time"]);
}

#[test]
fn a_hidden_list_reads_nothing() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    let body = body_of(&app, list);
    app.world_mut().entity_mut(body).insert(Visibility::Hidden);
    sync(&mut app);
    assert!(paths(&app, list).is_empty());
    assert!(app.world().get::<DiagnosticListCounts>(list).is_none());

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();
    assert_eq!(paths(&app, list).len(), 3);
}

fn show_tooltip(app: &mut App, header: Entity) {
    app.world_mut().trigger(ShowTooltip {
        entity: header,
        anchor: PopoverAnchor::Entity(header),
    });
    app.update();
}

fn tooltip_of(app: &App, header: Entity) -> String {
    app.world().get::<Tooltip>(header).unwrap().text.clone()
}

#[test]
fn a_hidden_tooltip_holds_only_lines_that_stay_the_same() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &CPU, &[10.0, 30.0]);
    sync(&mut app);

    let header = header_of(&app, row_of(&app, list, &CPU));
    let tooltip = tooltip_of(&app, header);
    let lines: Vec<&str> = tooltip.lines().collect();
    assert_eq!(lines[0], "system/cpu_usage");
    assert_eq!(lines[1], "Suffix: %");
    assert!(lines[2].starts_with("Keeps up to 120 measurements"));
    assert!(!tooltip.contains("Value") && !tooltip.contains("Disabled"));

    set_diagnostic_enabled(app.world_mut(), &CPU, false);
    sync(&mut app);
    assert!(tooltip_of(&app, header).ends_with("Disabled: it takes no new measurements"));
}

#[derive(Resource, Default)]
struct Inserted(usize);

#[test]
fn a_refresh_with_new_values_inserts_no_tooltip() {
    let mut app = diagnostics_app();
    app.init_resource::<Inserted>();
    app.add_observer(|_: On<Insert<Tooltip>>, mut inserted: ResMut<Inserted>| {
        inserted.0 += 1;
    });
    app.add_observer(
        |_: On<Insert<FeathersTooltipContent>>, mut inserted: ResMut<Inserted>| {
            inserted.0 += 1;
        },
    );
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0, 20.0]);
    measure(&mut app, &CPU, &[5.0]);
    sync(&mut app);
    let before = app.world().resource::<Inserted>().0;
    assert!(before > 0);

    let row = row_of(&app, list, &FRAME_TIME);
    measure(&mut app, &FRAME_TIME, &[17.0]);
    measure(&mut app, &CPU, &[6.0]);
    sync(&mut app);
    assert_eq!(numbers_of(&app, row)[0], "17 ms");
    assert_eq!(app.world().resource::<Inserted>().0, before);
}

#[test]
fn a_shown_tooltip_adds_the_latest_figures_and_follows_a_constant_row() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &CPU, &[5.0, 5.0]);
    sync(&mut app);
    let header = header_of(&app, row_of(&app, list, &CPU));

    show_tooltip(&mut app, header);
    let tooltip = tooltip_of(&app, header);
    let lines: Vec<&str> = tooltip.lines().collect();
    assert_eq!(lines[2], "Value: 5%");
    assert_eq!(lines[3], "Smoothed: 5%");
    assert_eq!(lines[4], "Average: 5%");
    assert_eq!(lines[5], "Min: 5%, max: 5%");
    assert!(lines[6].starts_with("History: 2 measurements over "));

    measure(&mut app, &CPU, &[5.0]);
    sync(&mut app);
    assert!(tooltip_of(&app, header).contains("History: 3 measurements over "));

    let level = DiagnosticPath::const_new("game/level");
    app.register_diagnostic(Diagnostic::new(level.clone()).with_max_history_length(2));
    let start = Instant::now();
    let at = |app: &mut App, seconds: u64| {
        let mut store = app.world_mut().resource_mut::<DiagnosticsStore>();
        store
            .get_mut(&level)
            .unwrap()
            .add_measurement(DiagnosticMeasurement {
                time: start + core::time::Duration::from_secs(seconds),
                value: 3.0,
            });
    };
    at(&mut app, 0);
    at(&mut app, 1);
    sync(&mut app);
    let level_header = header_of(&app, row_of(&app, list, &level));
    show_tooltip(&mut app, level_header);
    assert!(tooltip_of(&app, level_header).contains("History: 2 measurements over 1.0 s"));
    let shown = app
        .world()
        .get::<DiagnosticRowShown>(row_of(&app, list, &level))
        .cloned();
    at(&mut app, 4);
    sync(&mut app);
    assert_eq!(
        app.world()
            .get::<DiagnosticRowShown>(row_of(&app, list, &level))
            .cloned(),
        shown
    );
    assert!(tooltip_of(&app, level_header).contains("History: 2 measurements over 3.0 s"));

    app.world_mut().trigger(HideTooltip {
        entity: level_header,
    });
    app.world_mut().trigger(HideTooltip { entity: header });
    measure(&mut app, &CPU, &[5.0]);
    sync(&mut app);
    assert!(!tooltip_of(&app, header).contains("Value:"));
}

#[test]
fn a_diagnostic_added_between_refreshes_leaves_the_other_rows_alone() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0, 20.0]);
    measure(&mut app, &CPU, &[10.0]);
    sync(&mut app);
    let rows_before = rows(&app, list);
    let bars_before: Vec<Vec<Entity>> = rows_before.iter().map(|row| bars_of(&app, *row)).collect();

    app.register_diagnostic(Diagnostic::new(DiagnosticPath::const_new("audio/voices")));
    sync(&mut app);
    assert_eq!(
        paths(&app, list),
        [
            "audio/voices",
            "entity_count",
            "frame_time",
            "system/cpu_usage"
        ]
    );
    let rows_after = rows(&app, list);
    assert_eq!(rows_after[1..], rows_before[..]);
    let bars_after: Vec<Vec<Entity>> = rows_after[1..]
        .iter()
        .map(|row| bars_of(&app, *row))
        .collect();
    assert_eq!(bars_after, bars_before);
}

#[test]
fn values_that_are_not_finite_draw_no_bar_and_leave_the_scale_alone() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    measure(
        &mut app,
        &FRAME_TIME,
        &[10.0, f64::NAN, 20.0, f64::INFINITY, 15.0],
    );
    sync(&mut app);
    let row = row_of(&app, list, &FRAME_TIME);
    let heights = heights_of(&app, row);
    assert_eq!(
        heights[GRAPH_SAMPLES - 5..],
        [
            percent(8),
            percent(0),
            percent(100),
            percent(0),
            percent(54)
        ]
    );
    let [value, _, min, max] = numbers_of(&app, row);
    assert_eq!(
        (value.as_str(), min.as_str(), max.as_str()),
        ("15 ms", "10 ms", "20 ms")
    );
}

#[test]
fn a_long_history_draws_the_newest_values_oldest_on_the_left() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    let values: Vec<f64> = (0..100).map(f64::from).collect();
    measure(&mut app, &ENTITIES, &values);
    sync(&mut app);
    let row = row_of(&app, list, &ENTITIES);
    let heights: Vec<f32> = heights_of(&app, row)
        .into_iter()
        .map(|height| match height {
            Val::Percent(percent) => percent,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(heights.len(), GRAPH_SAMPLES);
    let expected: Vec<f32> = (100 - GRAPH_SAMPLES..100)
        .map(|value| (8.0 + 92.0 * value as f32 / 99.0).round())
        .collect();
    assert_eq!(heights, expected);
}

#[test]
fn a_row_spawns_its_bars_when_it_first_has_a_value_and_drops_them_when_dim() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    sync(&mut app);
    let row = row_of(&app, list, &FRAME_TIME);
    assert!(bars_of(&app, row).is_empty());

    measure(&mut app, &FRAME_TIME, &[10.0]);
    sync(&mut app);
    assert_eq!(bars_of(&app, row).len(), GRAPH_SAMPLES);

    set_diagnostic_enabled(app.world_mut(), &FRAME_TIME, false);
    sync(&mut app);
    assert!(bars_of(&app, row).is_empty());
}

#[derive(Resource, Default)]
struct Menus(Vec<Vec<OperationMenuItem>>);

fn menu_labels(app: &mut App, header: Entity) -> Vec<String> {
    app.world_mut().trigger(ContextMenuRequest {
        entity: header,
        position: Vec2::ZERO,
        camera: None,
    });
    app.world_mut().flush();
    app.world_mut()
        .resource_mut::<Menus>()
        .0
        .pop()
        .unwrap_or_default()
        .into_iter()
        .map(|item| match item {
            OperationMenuItem::Operation { label, .. } => label,
            OperationMenuItem::Separator => "-".into(),
            OperationMenuItem::Submenu { title, .. } => title,
        })
        .collect()
}

#[test]
fn the_row_menu_offers_disable_or_enable_by_state_and_copy_path() {
    let mut app = diagnostics_app();
    app.init_resource::<Menus>();
    app.add_observer(
        |show: On<ShowOperationContextMenu>, mut menus: ResMut<Menus>| {
            menus.0.push(show.items.clone());
        },
    );
    let list = spawn_list(&mut app);
    sync(&mut app);
    let header = header_of(&app, row_of(&app, list, &FRAME_TIME));
    assert_eq!(
        app.world().get::<DiagnosticRowMenu>(header).unwrap().path,
        FRAME_TIME
    );
    assert_eq!(menu_labels(&mut app, header), ["Disable", "Copy Path"]);

    set_diagnostic_enabled(app.world_mut(), &FRAME_TIME, false);
    assert_eq!(menu_labels(&mut app, header), ["Enable", "Copy Path"]);
    assert_eq!(
        app.world()
            .resource::<bevy_operations::OperationContextMenus>()
            .entries(DIAGNOSTIC_CONTEXT)
            .len(),
        2
    );
}

#[test]
fn toggle_flips_the_diagnostic_and_copy_puts_its_path_on_the_clipboard() {
    let mut app = diagnostics_app();
    app.init_resource::<Clipboard>();
    let list = spawn_list(&mut app);
    measure(&mut app, &FRAME_TIME, &[10.0]);
    sync(&mut app);
    let row = row_of(&app, list, &FRAME_TIME);
    let world = app.world_mut();

    let args = diagnostic_args(&FRAME_TIME);
    assert_eq!(
        world
            .run_operation_with::<ToggleDiagnostic>(args.clone())
            .unwrap(),
        OperationResult::Finished
    );
    assert!(
        !world
            .resource::<DiagnosticsStore>()
            .get(&FRAME_TIME)
            .unwrap()
            .is_enabled
    );
    app.update();
    assert_eq!(numbers_of(&app, row)[0], "-");

    let world = app.world_mut();
    world
        .run_operation_with::<ToggleDiagnostic>(args.clone())
        .unwrap();
    assert!(
        world
            .resource::<DiagnosticsStore>()
            .get(&FRAME_TIME)
            .unwrap()
            .is_enabled
    );

    assert_eq!(
        world
            .run_operation_with::<CopyDiagnosticPath>(diagnostic_args(&CPU))
            .unwrap(),
        OperationResult::Finished
    );
    let ClipboardRead::Ready(Ok(text)) = world.resource_mut::<Clipboard>().fetch_text() else {
        panic!("the clipboard holds no text");
    };
    assert_eq!(text, "system/cpu_usage");

    let missing = OperationArgs::new().with("path", "/".to_string());
    assert_eq!(
        world
            .operation_unavailable_reason(ToggleDiagnostic::ID, missing)
            .unwrap(),
        Some("No diagnostic has this path".into())
    );
    world.remove_resource::<Clipboard>();
    assert_eq!(
        world
            .operation_unavailable_reason(CopyDiagnosticPath::ID, args)
            .unwrap(),
        Some("No clipboard".into())
    );
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note_and_no_rows() {
    let mut app = diagnostics_app();
    let list = spawn_list(&mut app);
    sync(&mut app);
    assert_eq!(paths(&app, list).len(), 3);
    assert_eq!(note_of(&app, list), None);

    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    sync(&mut app);
    assert!(paths(&app, list).is_empty());
    assert_eq!(note_of(&app, list).as_deref(), Some(LOCAL_ONLY_NOTE));
}

/// Opens the diagnostic list in the current presentation of `app` and returns it after a
/// refresh, checking that its rows and count line are built.
pub(crate) fn opened_list(app: &mut App) -> Entity {
    app.insert_resource(DiagnosticsStore::default())
        .register_diagnostic(Diagnostic::new(FRAME_TIME).with_suffix("ms"));
    measure(app, &FRAME_TIME, &[16.0, 17.0]);
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::DIAGNOSTICS));
    app.update();
    sync(app);
    let world = app.world_mut();
    let list = world
        .query_filtered::<Entity, With<InspectorDiagnosticList>>()
        .single(world)
        .unwrap();
    assert_eq!(paths(app, list), ["frame_time"]);
    assert_eq!(
        text_of::<DiagnosticListCount>(app, body_of(app, list)),
        counts(app, list).to_string()
    );
    list
}

#[test]
fn the_panel_joins_the_bottom_edge_and_shows_in_the_overlay() {
    let panel = InspectorPanel::diagnostics();
    assert_eq!(panel.title(), "Diagnostics");
    assert_eq!(
        *panel.placement(),
        InspectorPanelPlacement::edge(DockEdge::Bottom)
    );

    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorDiagnosticsPlugin);
    crate::overlay::tests::press(&mut app);
    let list = opened_list(&mut app);
    let row = row_of(&app, list, &FRAME_TIME);
    assert_eq!(numbers_of(&app, row)[0], "17 ms");
    assert_eq!(bars_of(&app, row).len(), GRAPH_SAMPLES);
}
