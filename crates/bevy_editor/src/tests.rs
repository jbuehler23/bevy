use alloc::{
    string::{String, ToString},
    vec,
    vec::Vec,
};

use bevy_app::{App, AppExit, PostUpdate, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::{InheritedVisibility, Visibility};
use bevy_diagnostic::{
    DiagnosticPath, DiagnosticsPlugin, DiagnosticsStore, FrameCountPlugin,
    FrameTimeDiagnosticsPlugin,
};
use bevy_ecs::{
    entity::Entity,
    hierarchy::{ChildOf, Children},
    prelude::*,
};
use bevy_feathers::{
    controls::{
        Dimensionless, FeathersDockPlugin, FeathersMenuButton, FeathersMenuDivider,
        FeathersTabsPlugin, SplitPanePlugin, UnitsRegistry,
    },
    font_styles::InheritableFont,
    theme::{ThemeBackgroundColor, UiTheme},
    FeathersSystems,
};
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput},
    ButtonInput, ButtonState,
};
use bevy_input_focus::{tab_navigation::NavAction, FocusedInput, InputFocus, InputFocusVisible};
use bevy_inspector::{
    archetype_list::{ArchetypeListSync, InspectorArchetypeList, InspectorArchetypeRow},
    diagnostic_list::{DiagnosticListSync, InspectorDiagnosticList, InspectorDiagnosticRow},
    entity_tree::InspectorUi,
    observer_list::{
        InspectorObserverList, InspectorObserverRow, ObserverListFilter, ObserverListSync,
    },
    operation_menu::OperationShortcut,
    query_list::{InspectorQueryList, InspectorQueryRow, QueryListSync, QueryListText},
    schedule_list::{InspectorScheduleList, InspectorScheduleRow, ScheduleListSync},
    time_controls::TimeControls,
    CenterHeaderRow, CurrentPresentation, InspectorArchetypesPlugin, InspectorDefaultPanelsPlugin,
    InspectorDiagnosticsPlugin, InspectorDock, InspectorMode, InspectorObserversPlugin,
    InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPanels,
    InspectorPresentation, InspectorPresentationAppExt, InspectorPresentationRoot,
    InspectorPresentations, InspectorQueryPlugin, InspectorSchedulesPlugin, MovePanel,
    OpenInspectorPanel, PauseTime, PlayTime, SetInspectorMode, SetPresentation, StepTime,
    ToggleInspector,
};
use bevy_operations::{
    ActiveOperationContexts, KeyBinding, KeyChord, Operation, OperationArgs, OperationInfo,
    OperationKeymap, OperationRegistration, OperationResult, OperationsAppExt, OperationsWorldExt,
};
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_text::{EditableText, FontSize};
use bevy_time::TimeUpdateStrategy;
use bevy_ui::{
    widget::{ImageNode, Text},
    BackgroundColor, Display, InteractionDisabled, Node, UiSystems,
};
use bevy_ui_widgets::{
    Activate, DockEdge, DockNodeBinding, DockPlugin, DockTree, MenuAction, MenuEvent,
    MenuFocusState, MenuFocusSystem, MenuItemCheckbox, MenuPlugin, SubmenuItem, TabPlugin,
    ValueChange,
};

use crate::{
    menu::{EditorMenuBar, EditorMenuItem, EditorPanelMenu, ScenePaneMenuBar},
    status::{StatusFrameRate, StatusMode},
    EditorLogo, EditorMenu, EditorMenuAppExt, EditorMenuBarRow, EditorMenuEntry, EditorMenus,
    EditorPlugin, EditorRoot, EditorShellAppExt, Quit, ScenePaneMenus, ScenePaneSelector,
};

fn test_app() -> App {
    test_app_with(|_| {})
}

fn test_app_with(before_editor: impl FnOnce(&mut App)) -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        TabPlugin,
        DockPlugin,
        FeathersTabsPlugin,
        SplitPanePlugin,
        FeathersDockPlugin,
        MenuPlugin,
        InspectorDefaultPanelsPlugin,
    ));
    before_editor(&mut app);
    app.add_plugins(EditorPlugin::default());
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app.init_resource::<UiTheme>();
    app.init_resource::<ButtonInput<KeyCode>>();
    let mut units = UnitsRegistry::default();
    units.insert(&Dimensionless);
    app.insert_resource(units);
    app.init_resource::<InputFocus>();
    app.init_resource::<InputFocusVisible>();
    app.add_systems(PostUpdate, inherit_visibility.before(MenuFocusSystem));
    app.configure_sets(PostUpdate, (UiSystems::Prepare, UiSystems::Content).chain());
    app.configure_sets(PostUpdate, FeathersSystems.in_set(UiSystems::Content));
    app
}

fn inherit_visibility(
    roots: Query<Entity, Without<ChildOf>>,
    children: Query<&Children>,
    mut nodes: Query<(Option<&Visibility>, &mut InheritedVisibility)>,
) {
    fn visit(
        entity: Entity,
        parent_visible: bool,
        children: &Query<&Children>,
        nodes: &mut Query<(Option<&Visibility>, &mut InheritedVisibility)>,
    ) {
        let mut visible = parent_visible;
        if let Ok((visibility, mut inherited)) = nodes.get_mut(entity) {
            visible = match visibility {
                Some(Visibility::Hidden) => false,
                Some(Visibility::Visible) => true,
                _ => parent_visible,
            };
            inherited.set_if_neq(if visible {
                InheritedVisibility::VISIBLE
            } else {
                InheritedVisibility::HIDDEN
            });
        }
        for &child in children.get(entity).into_iter().flatten() {
            visit(child, visible, children, nodes);
        }
    }
    for root in &roots {
        visit(root, true, &children, &mut nodes);
    }
}

fn show_editor(app: &mut App) {
    app.update();
    let world = app.world_mut();
    world
        .run_operation_by_id_with(
            SetPresentation::ID,
            SetPresentation::args(EditorPlugin::KEY),
        )
        .unwrap();
    world.run_operation::<ToggleInspector>().unwrap();
    app.update();
    app.update();
}

fn single<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> Entity {
    let world = app.world_mut();
    world.query_filtered::<Entity, F>().single(world).unwrap()
}

fn text_under(world: &World, entity: Entity) -> String {
    core::iter::once(entity)
        .chain(descendants(world, entity))
        .find_map(|entity| world.get::<Text>(entity).map(|text| text.0.clone()))
        .unwrap_or_default()
}

fn descendants(world: &World, entity: Entity) -> Vec<Entity> {
    let mut found = Vec::new();
    for &child in world.get::<Children>(entity).into_iter().flatten() {
        found.push(child);
        found.extend(descendants(world, child));
    }
    found
}

#[derive(Debug, PartialEq)]
enum Shown {
    Item(String),
    Separator,
}

fn menu_bar_menus(app: &mut App) -> Vec<(String, Vec<Shown>)> {
    let bar = single::<With<EditorMenuBar>>(app);
    let world = app.world();
    world
        .get::<Children>(bar)
        .into_iter()
        .flatten()
        .filter(|&&menu| world.get::<EditorPanelMenu>(menu).is_none())
        .map(|&menu| {
            let children = world.get::<Children>(menu).unwrap();
            let button = children
                .iter()
                .find(|&child| world.get::<FeathersMenuButton>(child).is_some())
                .unwrap();
            let popup = children
                .iter()
                .find(|&child| world.get::<FeathersMenuButton>(child).is_none())
                .unwrap();
            let entries = world
                .get::<Children>(popup)
                .into_iter()
                .flatten()
                .map(|&entry| {
                    if world.get::<FeathersMenuDivider>(entry).is_some() {
                        Shown::Separator
                    } else {
                        assert!(world.get::<EditorMenuItem>(entry).is_some());
                        Shown::Item(text_under(world, entry))
                    }
                })
                .collect();
            (text_under(world, button), entries)
        })
        .collect()
}

fn debug_entries() -> Vec<Shown> {
    vec![
        item("Play"),
        item("Pause"),
        item("Step"),
        Shown::Separator,
        item("Edit Mode"),
        item("Preview Mode"),
    ]
}

fn item(label: &str) -> Shown {
    Shown::Item(label.into())
}

fn menu_item(app: &mut App, label: &str) -> Entity {
    let world = app.world_mut();
    let items: Vec<Entity> = world
        .query_filtered::<Entity, With<EditorMenuItem>>()
        .iter(world)
        .collect();
    items
        .into_iter()
        .find(|&item| text_under(app.world(), item) == label)
        .unwrap()
}

#[derive(Resource, Default)]
struct Resets {
    allowed: bool,
    count: u32,
}

fn register_reset(app: &mut App) {
    app.init_resource::<Resets>().register_operation_with(
        OperationRegistration::new(
            OperationInfo::new("test.reset", "Reset Scene"),
            |In(_): In<OperationArgs>, mut resets: ResMut<Resets>| {
                resets.count += 1;
                OperationResult::Finished
            },
        )
        .with_availability(|_: In<OperationArgs>, resets: Res<Resets>| resets.allowed),
    );
}

#[test]
fn the_menu_bar_lists_the_standard_menus_with_labels_from_the_operations() {
    let mut app = test_app_with(register_reset);
    app.add_editor_menu_entry(
        EditorMenus::PROJECT,
        EditorMenuEntry::operation_by_id("test.reset"),
    )
    .add_editor_menu_entry(EditorMenus::PROJECT, EditorMenuEntry::Separator)
    .add_editor_menu_entry(
        EditorMenus::PROJECT,
        EditorMenuEntry::operation_by_id("test.reset").with_label("Reset Again"),
    );
    show_editor(&mut app);
    assert_eq!(
        menu_bar_menus(&mut app),
        [
            ("File".to_string(), vec![item("Quit")]),
            ("Edit".to_string(), vec![]),
            ("Debug".to_string(), debug_entries()),
            (
                "Project".to_string(),
                vec![item("Reset Scene"), Shown::Separator, item("Reset Again")]
            ),
            ("Help".to_string(), vec![item("Command Palette")]),
        ]
    );
}

#[test]
fn a_menu_entry_runs_its_operation_and_is_disabled_while_unavailable() {
    let mut app = test_app_with(register_reset);
    app.add_editor_menu_entry(
        EditorMenus::PROJECT,
        EditorMenuEntry::operation_by_id("test.reset"),
    );
    show_editor(&mut app);
    let reset = menu_item(&mut app, "Reset Scene");
    assert!(app.world().get::<InteractionDisabled>(reset).is_some());
    let step = menu_item(&mut app, "Step");
    assert!(app.world().get::<InteractionDisabled>(step).is_some());
    let play = menu_item(&mut app, "Play");
    assert!(app.world().get::<InteractionDisabled>(play).is_none());

    app.world_mut().resource_mut::<Resets>().allowed = true;
    app.update();
    assert!(app.world().get::<InteractionDisabled>(reset).is_none());
    app.world_mut().trigger(Activate { entity: reset });
    app.update();
    assert_eq!(app.world().resource::<Resets>().count, 1);
}

#[test]
fn a_submenu_entry_holds_items_that_run_their_operations() {
    let mut app = test_app_with(register_reset);
    app.add_editor_menu_entry(
        EditorMenus::PROJECT,
        EditorMenuEntry::submenu("Scene", [EditorMenuEntry::operation_by_id("test.reset")]),
    );
    app.world_mut().resource_mut::<Resets>().allowed = true;
    show_editor(&mut app);

    let reset = menu_item(&mut app, "Reset Scene");
    let submenu = app
        .world()
        .get::<ChildOf>(reset)
        .and_then(|popup| app.world().get::<ChildOf>(popup.parent()))
        .map(ChildOf::parent)
        .unwrap();
    assert!(app.world().get::<SubmenuItem>(submenu).is_some());
    assert_eq!(text_under(app.world(), submenu), "Scene");

    app.world_mut().trigger(Activate { entity: reset });
    app.update();
    assert_eq!(app.world().resource::<Resets>().count, 1);
}

#[test]
fn an_entry_added_later_appears_in_the_menu_bar() {
    let mut app = test_app_with(register_reset);
    show_editor(&mut app);
    app.add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::Separator)
        .add_editor_menu_entry(
            EditorMenus::EDIT,
            EditorMenuEntry::operation_by_id("test.reset"),
        );
    app.update();
    let menus = menu_bar_menus(&mut app);
    assert_eq!(menus[1], ("Edit".to_string(), vec![item("Reset Scene")]));
    let mut debug = debug_entries();
    debug.push(Shown::Separator);
    assert_eq!(menus[2].1, debug);
}

#[test]
fn an_entry_for_an_operation_registered_later_takes_its_label() {
    let mut app = test_app();
    app.add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation_by_id("test.reset"),
    );
    show_editor(&mut app);
    assert_eq!(menu_bar_menus(&mut app)[1].1, [item("test.reset")]);
    let reset = menu_item(&mut app, "test.reset");
    assert!(app.world().get::<InteractionDisabled>(reset).is_some());

    register_reset(&mut app);
    app.update();
    assert_eq!(menu_bar_menus(&mut app)[1].1, [item("Reset Scene")]);
}

#[test]
fn the_menu_bar_shows_the_standard_menus_with_the_panel_menu_and_the_presentation_dropdown() {
    let mut app = test_app();
    show_editor(&mut app);
    let titles: Vec<String> = bar_menu_buttons(&mut app)
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    assert_eq!(
        titles,
        ["File", "Edit", "Panel", "Debug", "Project", "Help", "Editor"]
    );
    let logo = single::<With<EditorLogo>>(&mut app);
    let world = app.world();
    let brand = world.get::<ChildOf>(logo).unwrap().parent();
    let title_fonts = bar_menu_buttons(&mut app)
        .into_iter()
        .filter(|(title, _)| title != "Editor")
        .map(|(_, button)| button)
        .chain([brand]);
    for entity in title_fonts {
        let font = app.world().get::<InheritableFont>(entity).unwrap();
        assert!(matches!(font.font_size, FontSize::Px(13.0)));
    }
    let bar = menu_bar(&mut app);
    let root = single::<With<EditorRoot>>(&mut app);
    let world = app.world();
    assert_eq!(text_under(world, bar), "Bevy");
    assert!(descendants(world, bar)
        .into_iter()
        .any(|entity| world.get::<TimeControls>(entity).is_some()));
    assert!(world.get::<InspectorUi>(root).is_some());
}

#[test]
fn an_app_menu_sits_between_project_and_help_and_is_hidden_while_empty() {
    let mut app = test_app_with(register_reset);
    app.add_editor_menu("Scene");
    show_editor(&mut app);
    let titles = |app: &mut App| -> Vec<String> {
        bar_menu_buttons(app)
            .into_iter()
            .map(|(title, _)| title)
            .collect()
    };
    assert!(!titles(&mut app).contains(&"Scene".to_string()));

    app.add_editor_menu_entry("Scene", EditorMenuEntry::operation_by_id("test.reset"));
    app.update();
    assert_eq!(
        titles(&mut app),
        ["File", "Edit", "Panel", "Debug", "Project", "Scene", "Help", "Editor"]
    );
}

#[test]
fn an_empty_standard_menu_is_disabled_until_it_gains_an_entry() {
    let mut app = test_app_with(register_reset);
    show_editor(&mut app);
    let button = |app: &mut App, title: &str| {
        bar_menu_buttons(app)
            .into_iter()
            .find(|(shown, _)| shown == title)
            .unwrap()
            .1
    };
    for (title, disabled) in [
        ("File", false),
        ("Edit", true),
        ("Panel", false),
        ("Debug", false),
        ("Project", true),
        ("Help", false),
    ] {
        let button = button(&mut app, title);
        assert_eq!(
            app.world().get::<InteractionDisabled>(button).is_some(),
            disabled,
            "{title}"
        );
    }

    let edit = button(&mut app, "Edit");
    app.world_mut().trigger(Activate { entity: edit });
    app.update();
    let menu = menu_titled(&mut app, "Edit");
    let popup = popup_of(&app, menu);
    assert_ne!(
        app.world().get::<Visibility>(popup),
        Some(&Visibility::Visible)
    );

    app.add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation_by_id("test.reset"),
    );
    app.update();
    let edit = button(&mut app, "Edit");
    assert!(app.world().get::<InteractionDisabled>(edit).is_none());
}

#[test]
fn quit_writes_app_exit() {
    let mut app = test_app();
    show_editor(&mut app);
    assert_eq!(app.should_exit(), None);
    let quit = menu_item(&mut app, "Quit");
    app.world_mut().trigger(Activate { entity: quit });
    app.update();
    assert_eq!(app.should_exit(), Some(AppExit::Success));
}

#[test]
fn the_mode_entries_set_the_inspector_mode() {
    let mut app = test_app();
    show_editor(&mut app);
    let preview = menu_item(&mut app, "Preview Mode");
    app.world_mut().trigger(Activate { entity: preview });
    app.update();
    assert_eq!(
        *app.world().resource::<InspectorMode>(),
        InspectorMode::Preview
    );

    let edit = menu_item(&mut app, "Edit Mode");
    app.world_mut().trigger(Activate { entity: edit });
    app.update();
    assert_eq!(
        *app.world().resource::<InspectorMode>(),
        InspectorMode::Edit
    );
}

#[test]
fn the_status_bar_shows_the_mode_and_follows_it() {
    let mut app = test_app();
    show_editor(&mut app);
    let mode = single::<With<StatusMode>>(&mut app);
    assert_eq!(app.world().get::<Text>(mode).unwrap().0, "Edit mode");

    *app.world_mut().resource_mut::<InspectorMode>() = InspectorMode::Preview;
    app.update();
    assert_eq!(app.world().get::<Text>(mode).unwrap().0, "Preview mode");
}

#[test]
fn the_frame_rate_is_left_out_without_frame_time_diagnostics() {
    let mut app = test_app();
    show_editor(&mut app);
    let rate = single::<With<StatusFrameRate>>(&mut app);
    assert_eq!(
        app.world().get::<Node>(rate).unwrap().display,
        Display::None
    );
}

#[test]
fn the_frame_rate_is_shown_with_frame_time_diagnostics() {
    let mut app = test_app_with(|app| {
        app.add_plugins((
            DiagnosticsPlugin,
            FrameCountPlugin,
            FrameTimeDiagnosticsPlugin::default(),
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(20),
        ));
    });
    show_editor(&mut app);
    for _ in 0..3 {
        app.update();
    }
    let rate = single::<With<StatusFrameRate>>(&mut app);
    assert_ne!(
        app.world().get::<Node>(rate).unwrap().display,
        Display::None
    );
    assert_eq!(app.world().get::<Text>(rate).unwrap().0, "50 FPS  20.0 ms");
}

#[test]
fn a_disabled_frame_time_or_fps_diagnostic_leaves_the_status_bar() {
    let mut app = test_app_with(|app| {
        app.add_plugins((
            DiagnosticsPlugin,
            FrameCountPlugin,
            FrameTimeDiagnosticsPlugin::default(),
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(20),
        ));
    });
    show_editor(&mut app);
    for _ in 0..3 {
        app.update();
    }
    let rate = single::<With<StatusFrameRate>>(&mut app);
    let set_enabled = |app: &mut App, path: &DiagnosticPath, enabled: bool| {
        let mut store = app.world_mut().resource_mut::<DiagnosticsStore>();
        store.get_mut(path).unwrap().is_enabled = enabled;
    };

    set_enabled(&mut app, &FrameTimeDiagnosticsPlugin::FRAME_TIME, false);
    for _ in 0..30 {
        app.update();
    }
    assert_eq!(app.world().get::<Text>(rate).unwrap().0, "50 FPS");

    set_enabled(&mut app, &FrameTimeDiagnosticsPlugin::FPS, false);
    app.update();
    assert_eq!(
        app.world().get::<Node>(rate).unwrap().display,
        Display::None
    );
}

#[derive(Component, Default, Clone)]
struct AppPanel;

fn app_panel() -> impl Scene {
    bsn! { AppPanel }
}

fn on_ping(_: On<Pong>) {}

#[derive(Event)]
struct Pong;

#[test]
fn the_observer_list_joins_the_bottom_group_of_the_editor_and_lists_observers() {
    let mut app = test_app_with(|app| {
        app.add_plugins(InspectorObserversPlugin);
    });
    app.world_mut()
        .resource_mut::<ObserverListFilter>()
        .hide_engine = false;
    let observer = app.world_mut().add_observer(on_ping).id();
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let tabs = |key: &str| -> Vec<String> {
        let (leaf, _) = tree.find_panel(key).unwrap();
        tree.leaf(leaf)
            .unwrap()
            .tabs()
            .iter()
            .map(|tab| tab.panel.as_str().into())
            .collect()
    };
    assert_eq!(
        tabs(InspectorPanels::ENTITIES),
        [InspectorPanels::ENTITIES, InspectorPanels::RESOURCES]
    );
    assert_eq!(
        tabs(InspectorPanels::OBSERVERS),
        [InspectorPanels::OBSERVERS]
    );

    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::OBSERVERS));
    app.update();
    app.world_mut()
        .resource_mut::<ObserverListSync>()
        .set_dirty();
    app.update();
    let list = single::<With<InspectorObserverList>>(&mut app);
    let rows: Vec<Entity> = descendants(app.world(), list)
        .into_iter()
        .filter_map(|row| Some(app.world().get::<InspectorObserverRow>(row)?.observer))
        .collect();
    assert!(rows.contains(&observer));
}

#[derive(Component)]
struct Cargo;

#[test]
fn the_archetype_list_joins_the_bottom_group_after_the_observers_and_lists_archetypes() {
    let mut app = test_app_with(|app| {
        app.add_plugins((InspectorObserversPlugin, InspectorArchetypesPlugin));
    });
    let cargo = app.world_mut().spawn(Cargo).id();
    let archetype = app.world().entity(cargo).location().archetype_id;
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let (bottom, _) = tree.find_panel(InspectorPanels::ARCHETYPES).unwrap();
    let tabs: Vec<String> = tree
        .leaf(bottom)
        .unwrap()
        .tabs()
        .iter()
        .map(|tab| tab.panel.as_str().into())
        .collect();
    assert_eq!(
        tabs,
        [InspectorPanels::OBSERVERS, InspectorPanels::ARCHETYPES]
    );
    let (left, _) = tree.find_panel(InspectorPanels::ENTITIES).unwrap();
    assert_ne!(left, bottom);

    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::ARCHETYPES));
    app.update();
    app.world_mut()
        .resource_mut::<ArchetypeListSync>()
        .set_dirty();
    app.update();
    let list = single::<With<InspectorArchetypeList>>(&mut app);
    let rows: Vec<_> = descendants(app.world(), list)
        .into_iter()
        .filter_map(|row| Some(app.world().get::<InspectorArchetypeRow>(row)?.archetype))
        .collect();
    assert!(rows.contains(&archetype));
}

#[test]
fn the_schedule_list_joins_the_bottom_group_after_the_archetypes_and_lists_schedules() {
    let mut app = test_app_with(|app| {
        app.add_plugins((
            InspectorObserversPlugin,
            InspectorArchetypesPlugin,
            InspectorSchedulesPlugin,
        ));
    });
    app.add_systems(
        bevy_app::Update,
        IntoSystem::into_system(|| {}).with_name("my_game::tick"),
    );
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let (bottom, _) = tree.find_panel(InspectorPanels::SCHEDULES).unwrap();
    let tabs: Vec<String> = tree
        .leaf(bottom)
        .unwrap()
        .tabs()
        .iter()
        .map(|tab| tab.panel.as_str().into())
        .collect();
    assert_eq!(
        tabs,
        [
            InspectorPanels::OBSERVERS,
            InspectorPanels::ARCHETYPES,
            InspectorPanels::SCHEDULES
        ]
    );

    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::SCHEDULES));
    app.update();
    app.world_mut()
        .resource_mut::<ScheduleListSync>()
        .set_dirty();
    app.update();
    app.update();
    let list = single::<With<InspectorScheduleList>>(&mut app);
    let rows = descendants(app.world(), list)
        .into_iter()
        .filter(|row| app.world().get::<InspectorScheduleRow>(*row).is_some())
        .count();
    assert!(rows > 0);
}

#[test]
fn the_diagnostic_list_joins_the_bottom_group_after_the_schedules_and_lists_frame_time() {
    let mut app = test_app_with(|app| {
        app.add_plugins((
            DiagnosticsPlugin,
            FrameCountPlugin,
            FrameTimeDiagnosticsPlugin::default(),
            InspectorObserversPlugin,
            InspectorArchetypesPlugin,
            InspectorSchedulesPlugin,
            InspectorDiagnosticsPlugin,
        ))
        .insert_resource(TimeUpdateStrategy::ManualDuration(
            core::time::Duration::from_millis(20),
        ));
    });
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let (bottom, _) = tree.find_panel(InspectorPanels::DIAGNOSTICS).unwrap();
    let tabs: Vec<String> = tree
        .leaf(bottom)
        .unwrap()
        .tabs()
        .iter()
        .map(|tab| tab.panel.as_str().into())
        .collect();
    assert_eq!(
        tabs,
        [
            InspectorPanels::OBSERVERS,
            InspectorPanels::ARCHETYPES,
            InspectorPanels::SCHEDULES,
            InspectorPanels::DIAGNOSTICS
        ]
    );

    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::DIAGNOSTICS));
    app.update();
    app.world_mut()
        .resource_mut::<DiagnosticListSync>()
        .set_dirty();
    app.update();
    let list = single::<With<InspectorDiagnosticList>>(&mut app);
    let paths: Vec<String> = descendants(app.world(), list)
        .into_iter()
        .filter_map(|row| {
            Some(
                app.world()
                    .get::<InspectorDiagnosticRow>(row)?
                    .path
                    .to_string(),
            )
        })
        .collect();
    assert!(paths.contains(&"frame_time".to_string()));
    assert!(paths.contains(&"fps".to_string()));
}

#[test]
fn the_query_list_joins_the_bottom_group_after_the_diagnostics_and_lists_matches() {
    let mut app = test_app_with(|app| {
        app.add_plugins((
            InspectorObserversPlugin,
            InspectorArchetypesPlugin,
            InspectorSchedulesPlugin,
            InspectorDiagnosticsPlugin,
            InspectorQueryPlugin,
        ));
    });
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let (bottom, _) = tree.find_panel(InspectorPanels::QUERY).unwrap();
    let tabs: Vec<String> = tree
        .leaf(bottom)
        .unwrap()
        .tabs()
        .iter()
        .map(|tab| tab.panel.as_str().into())
        .collect();
    assert_eq!(
        tabs,
        [
            InspectorPanels::OBSERVERS,
            InspectorPanels::ARCHETYPES,
            InspectorPanels::SCHEDULES,
            InspectorPanels::DIAGNOSTICS,
            InspectorPanels::QUERY
        ]
    );

    let named = app.world_mut().spawn(Name::new("Queried")).id();
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::QUERY));
    app.update();
    app.world_mut().resource_mut::<QueryListText>().0 = "Name !Node".into();
    app.world_mut().resource_mut::<QueryListSync>().set_dirty();
    app.update();
    let list = single::<With<InspectorQueryList>>(&mut app);
    let listed: Vec<Entity> = descendants(app.world(), list)
        .into_iter()
        .filter_map(|row| Some(app.world().get::<InspectorQueryRow>(row)?.entity))
        .collect();
    assert!(listed.contains(&named));
}

#[test]
fn the_editor_dock_shows_the_registered_panels_in_their_placements_around_a_see_through_center() {
    let mut app = test_app();
    app.register_inspector_panel(
        "app.log",
        InspectorPanel::new(
            "Log",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            app_panel,
        ),
    );
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let root = single::<With<EditorRoot>>(&mut app);
    assert_eq!(
        app.world().get::<ChildOf>(dock).map(ChildOf::parent),
        Some(root)
    );
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let tabs_of = |key: &str| {
        let (leaf, _) = tree.find_panel(key).unwrap();
        let tabs: Vec<String> = tree
            .leaf(leaf)
            .unwrap()
            .tabs()
            .iter()
            .map(|tab| tab.panel.as_str().into())
            .collect();
        (leaf, tabs)
    };
    let (left, left_tabs) = tabs_of(InspectorPanels::ENTITIES);
    assert_eq!(
        left_tabs,
        [InspectorPanels::ENTITIES, InspectorPanels::RESOURCES]
    );
    let (right, right_tabs) = tabs_of(InspectorPanels::DETAILS);
    assert_eq!(right_tabs, [InspectorPanels::DETAILS]);
    let (bottom, bottom_tabs) = tabs_of("app.log");
    assert_eq!(bottom_tabs, ["app.log"]);
    let center = tree
        .leaves()
        .find(|(_, leaf)| leaf.is_persistent())
        .unwrap()
        .0;
    assert_eq!(tree.parent_of(bottom), tree.parent_of(center));
    let root_split = tree.node(tree.root()).unwrap().as_split().unwrap();
    let columns: Vec<_> = root_split
        .children()
        .iter()
        .map(|child| child.node)
        .collect();
    assert_eq!(columns, [left, tree.parent_of(center).unwrap(), right]);
    single::<With<AppPanel>>(&mut app);

    let world = app.world_mut();
    let groups: Vec<(Entity, DockNodeBinding)> = world
        .query::<(Entity, &DockNodeBinding)>()
        .iter(world)
        .filter(|(_, binding)| binding.dock == dock)
        .map(|(entity, binding)| (entity, *binding))
        .collect();
    let group = |node| {
        groups
            .iter()
            .find(|(_, binding)| binding.node == node)
            .unwrap()
            .0
    };
    let center_group = group(center);
    let world = app.world();
    assert_eq!(world.get::<Pickable>(center_group), Some(&Pickable::IGNORE));
    assert!(world.get::<BackgroundColor>(center_group).is_none());
    assert!(world.get::<ThemeBackgroundColor>(center_group).is_none());
    for side in [left, right, bottom] {
        assert!(world.get::<ThemeBackgroundColor>(group(side)).is_some());
    }
    assert_eq!(world.get::<Pickable>(root), Some(&Pickable::IGNORE));
    assert_eq!(world.get::<Pickable>(dock), Some(&Pickable::IGNORE));
}

#[test]
fn the_editor_is_registered_as_a_presentation_with_the_standard_menus() {
    let app = test_app();
    let presentations = app.world().resource::<InspectorPresentations>();
    assert_eq!(
        presentations
            .get(EditorPlugin::KEY)
            .map(InspectorPresentation::label),
        Some("Editor")
    );
    let menus = app.world().resource::<EditorMenus>();
    let titles: Vec<&str> = menus.iter().map(EditorMenu::title).collect();
    assert_eq!(
        titles,
        ["File", "Edit", "Panel", "Debug", "Project", "Help"]
    );
    assert_eq!(
        menus.get(EditorMenus::FILE).unwrap().entries(),
        [EditorMenuEntry::operation::<Quit>()]
    );
    assert_eq!(
        menus.get(EditorMenus::DEBUG).unwrap().entries(),
        [
            EditorMenuEntry::operation::<PlayTime>(),
            EditorMenuEntry::operation::<PauseTime>(),
            EditorMenuEntry::operation::<StepTime>(),
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<SetInspectorMode>()
                .with_args(SetInspectorMode::args(InspectorMode::Edit))
                .with_label("Edit Mode"),
            EditorMenuEntry::operation::<SetInspectorMode>()
                .with_args(SetInspectorMode::args(InspectorMode::Preview))
                .with_label("Preview Mode"),
        ]
    );
}

#[test]
fn toggling_hides_and_shows_the_editor() {
    let mut app = test_app();
    show_editor(&mut app);
    let root = single::<With<EditorRoot>>(&mut app);
    app.world_mut().run_operation::<ToggleInspector>().unwrap();
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Hidden)
    );
    app.world_mut().run_operation::<ToggleInspector>().unwrap();
    assert_eq!(
        app.world().get::<Visibility>(root),
        Some(&Visibility::Inherited)
    );
}

fn menu_titled(app: &mut App, title: &str) -> Entity {
    let bar = single::<With<EditorMenuBar>>(app);
    let world = app.world();
    world
        .get::<Children>(bar)
        .unwrap()
        .iter()
        .find(|&menu| text_under(world, menu) == title)
        .unwrap()
}

fn popup_of(app: &App, menu: Entity) -> Entity {
    let world = app.world();
    world
        .get::<Children>(menu)
        .unwrap()
        .iter()
        .find(|&child| world.get::<FeathersMenuButton>(child).is_none())
        .unwrap()
}

fn open_menu(app: &mut App, title: &str) -> Entity {
    let menu = menu_titled(app, title);
    let button = app
        .world()
        .get::<Children>(menu)
        .unwrap()
        .iter()
        .find(|&child| app.world().get::<FeathersMenuButton>(child).is_some())
        .unwrap();
    app.world_mut().trigger(MenuEvent {
        source: button,
        action: MenuAction::Open(NavAction::First),
    });
    app.update();
    assert!(menu_is_open(app, menu));
    menu
}

fn menu_is_open(app: &App, menu: Entity) -> bool {
    let popup = popup_of(app, menu);
    app.world().get::<Visibility>(popup) == Some(&Visibility::Visible)
        && app.world().get::<MenuFocusState>(popup) == Some(&MenuFocusState::Open)
}

#[test]
fn an_open_menu_stays_open_when_another_menu_gains_an_entry() {
    let mut app = test_app_with(register_reset);
    app.add_editor_menu_entry(
        EditorMenus::EDIT,
        EditorMenuEntry::operation_by_id("test.reset"),
    );
    show_editor(&mut app);
    let debug = open_menu(&mut app, "Debug");
    let focused = app.world().resource::<InputFocus>().get();
    assert!(focused.is_some());

    app.add_editor_menu_entry(EditorMenus::EDIT, EditorMenuEntry::Separator);
    app.update();
    assert_eq!(menu_titled(&mut app, "Debug"), debug);
    assert!(menu_is_open(&app, debug));
    assert_eq!(app.world().resource::<InputFocus>().get(), focused);
    assert_eq!(
        menu_bar_menus(&mut app)[1].1,
        [item("Reset Scene"), Shown::Separator]
    );
}

#[test]
fn rebuilding_the_focused_menu_clears_the_focus() {
    let mut app = test_app();
    show_editor(&mut app);
    let debug = open_menu(&mut app, "Debug");
    assert!(app.world().resource::<InputFocus>().get().is_some());

    app.add_editor_menu_entry(EditorMenus::DEBUG, EditorMenuEntry::Separator);
    app.update();
    assert!(app.world().get_entity(debug).is_err());
    assert_eq!(app.world().resource::<InputFocus>().get(), None);
    let mut entries = debug_entries();
    entries.push(Shown::Separator);
    assert_eq!(menu_bar_menus(&mut app)[2].1, entries);
}

fn menu_bar(app: &mut App) -> Entity {
    single::<With<EditorMenuBarRow>>(app)
}

fn bar_menu_buttons(app: &mut App) -> Vec<(String, Entity)> {
    let bar = menu_bar(app);
    let world = app.world();
    descendants(world, bar)
        .into_iter()
        .filter(|&entity| world.get::<FeathersMenuButton>(entity).is_some())
        .map(|button| (text_under(world, button), button))
        .collect()
}

fn has_chevron(world: &World, button: Entity) -> bool {
    descendants(world, button)
        .into_iter()
        .any(|entity| world.get::<ImageNode>(entity).is_some())
}

#[test]
fn the_menu_bar_menus_are_plain_words_without_a_view_menu() {
    let mut app = test_app();
    show_editor(&mut app);
    let buttons = bar_menu_buttons(&mut app);
    assert!(buttons.iter().all(|(title, _)| title != "View"));
    let world = app.world();
    for (title, button) in &buttons {
        assert_eq!(
            has_chevron(world, *button),
            title == "Editor",
            "chevron on {title}"
        );
    }
}

const SECOND: &str = "second";

#[derive(Component, Default, Clone)]
struct SecondRoot;

fn second_presentation() -> impl Scene {
    bsn! { SecondRoot }
}

fn register_second(app: &mut App) {
    app.register_inspector_presentation(
        SECOND,
        InspectorPresentation::new("Second", second_presentation),
    );
}

#[test]
fn the_presentation_dropdown_shows_the_current_presentation() {
    let mut app = test_app_with(register_second);
    show_editor(&mut app);
    let (_, dropdown) = bar_menu_buttons(&mut app).pop().unwrap();
    assert_eq!(text_under(app.world(), dropdown), "Editor");

    *app.world_mut().resource_mut::<CurrentPresentation>() = CurrentPresentation::new(SECOND);
    app.update();
    assert_eq!(text_under(app.world(), dropdown), "Second");
}

#[test]
fn choosing_a_presentation_from_the_dropdown_switches_to_it() {
    let mut app = test_app_with(register_second);
    show_editor(&mut app);
    let (_, dropdown) = bar_menu_buttons(&mut app).pop().unwrap();
    let menu = app.world().get::<ChildOf>(dropdown).unwrap().parent();
    let popup = popup_of(&app, menu);
    let world = app.world();
    let items: Vec<(String, Entity)> = world
        .get::<Children>(popup)
        .unwrap()
        .iter()
        .map(|item| (text_under(world, item), item))
        .collect();
    let labels: Vec<&str> = items.iter().map(|(label, _)| label.as_str()).collect();
    assert_eq!(labels, ["Second", "Editor"]);

    assert!(app.world().get::<MenuItemCheckbox>(items[0].1).is_some());
    app.world_mut().trigger(ValueChange {
        source: items[0].1,
        value: true,
        is_final: true,
    });
    app.update();
    assert_eq!(app.world().resource::<CurrentPresentation>().key(), SECOND);
    let world = app.world_mut();
    let roots: Vec<String> = world
        .query::<&InspectorPresentationRoot>()
        .iter(world)
        .map(|root| root.key().to_string())
        .collect();
    assert_eq!(roots, [SECOND]);
    single::<With<SecondRoot>>(&mut app);
}

#[test]
fn the_menu_bar_starts_with_the_bevy_logo() {
    let mut app = test_app();
    show_editor(&mut app);
    let bar = menu_bar(&mut app);
    let logo = single::<With<EditorLogo>>(&mut app);
    let world = app.world();
    assert_eq!(
        descendants(world, bar).first(),
        Some(&world.get::<ChildOf>(logo).unwrap().parent())
    );
    let image = world.get::<ImageNode>(logo).unwrap();
    assert_eq!(
        image.image.path().map(ToString::to_string).as_deref(),
        Some("embedded://bevy_editor/assets/bevy_bird.png")
    );
}

fn scene_pane_menus(app: &mut App) -> Vec<(String, bool)> {
    let bar = single::<With<ScenePaneMenuBar>>(app);
    let world = app.world();
    descendants(world, bar)
        .into_iter()
        .filter(|&entity| world.get::<FeathersMenuButton>(entity).is_some())
        .map(|button| {
            (
                text_under(world, button),
                world.get::<InteractionDisabled>(button).is_some(),
            )
        })
        .collect()
}

fn center_group(app: &mut App) -> Entity {
    let dock = single::<With<InspectorDock>>(app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    let center = tree
        .leaves()
        .find(|(_, leaf)| leaf.is_persistent())
        .unwrap()
        .0;
    let world = app.world_mut();
    world
        .query::<(Entity, &DockNodeBinding)>()
        .iter(world)
        .find(|(_, binding)| binding.dock == dock && binding.node == center)
        .unwrap()
        .0
}

#[test]
fn the_scene_pane_header_shows_the_scene_menus_disabled_while_empty() {
    let mut app = test_app();
    show_editor(&mut app);
    let row = single::<With<CenterHeaderRow>>(&mut app);
    let center = center_group(&mut app);
    let world = app.world();
    assert_eq!(world.get::<ChildOf>(row).map(ChildOf::parent), Some(center));
    assert_eq!(world.get::<Children>(center).unwrap()[0], row);
    assert_eq!(world.get::<Node>(row).unwrap().display, Display::Flex);
    let bar = single::<With<ScenePaneMenuBar>>(&mut app);
    assert!(descendants(app.world(), row).contains(&bar));
    assert_eq!(
        scene_pane_menus(&mut app),
        ScenePaneMenus::STANDARD.map(|title| (title.to_string(), true))
    );
    assert_eq!(
        ScenePaneMenus::STANDARD,
        ["View", "Select", "Add", "Entity"]
    );
}

#[test]
fn the_scene_pane_header_starts_with_a_disabled_scene_view_selector() {
    let mut app = test_app();
    show_editor(&mut app);
    let row = single::<With<CenterHeaderRow>>(&mut app);
    let selector = single::<With<ScenePaneSelector>>(&mut app);
    let world = app.world();
    assert!(descendants(world, row).contains(&selector));
    assert!(world.get::<FeathersMenuButton>(selector).is_some());
    assert!(world.get::<InteractionDisabled>(selector).is_some());
    let icons: Vec<String> = descendants(world, selector)
        .into_iter()
        .filter_map(|entity| world.get::<ImageNode>(entity)?.image.path())
        .map(ToString::to_string)
        .collect();
    assert_eq!(icons[0], bevy_inspector::icons::SCENE_VIEW);
    let bar = single::<With<ScenePaneMenuBar>>(&mut app);
    assert!(!descendants(app.world(), bar).contains(&selector));
}

#[test]
fn the_scene_pane_header_catches_the_pointer_only_over_its_row() {
    let mut app = test_app();
    show_editor(&mut app);
    let row = single::<With<CenterHeaderRow>>(&mut app);
    let center = center_group(&mut app);
    let world = app.world();
    assert_eq!(world.get::<Pickable>(center), Some(&Pickable::IGNORE));
    assert!(world.get::<BackgroundColor>(center).is_none());
    assert!(world.get::<Pickable>(row).is_none());
    assert!(world.get::<ThemeBackgroundColor>(row).is_some());
    for &child in world.get::<Children>(center).unwrap() {
        if child != row && world.get::<bevy_ui_widgets::TabList>(child).is_none() {
            assert_eq!(world.get::<Pickable>(child), Some(&Pickable::IGNORE));
        }
    }
}

#[test]
fn a_scene_pane_menu_enables_when_it_gains_an_entry_that_runs_its_operation() {
    let mut app = test_app_with(register_reset);
    show_editor(&mut app);
    app.add_scene_pane_menu_entry(
        ScenePaneMenus::ADD,
        EditorMenuEntry::operation_by_id("test.reset"),
    );
    app.world_mut().resource_mut::<Resets>().allowed = true;
    app.update();
    assert_eq!(
        scene_pane_menus(&mut app),
        [
            ("View".to_string(), true),
            ("Select".to_string(), true),
            ("Add".to_string(), false),
            ("Entity".to_string(), true),
        ]
    );
    let reset = menu_item(&mut app, "Reset Scene");
    let bar = single::<With<ScenePaneMenuBar>>(&mut app);
    assert!(descendants(app.world(), bar).contains(&reset));
    app.world_mut().trigger(Activate { entity: reset });
    app.update();
    assert_eq!(app.world().resource::<Resets>().count, 1);
}

fn shortcut_of(app: &mut App, label: &str) -> Option<String> {
    let item = menu_item(app, label);
    let world = app.world();
    descendants(world, item).into_iter().find_map(|entity| {
        world.get::<OperationShortcut>(entity)?;
        let shown = world.get::<Node>(entity)?.display != Display::None;
        shown.then(|| world.get::<Text>(entity).unwrap().0.clone())
    })
}

#[test]
fn menu_items_show_their_bound_chord_and_follow_a_rebind() {
    let mut app = test_app();
    show_editor(&mut app);
    assert_eq!(shortcut_of(&mut app, "Step").as_deref(), Some("F10"));
    assert_eq!(shortcut_of(&mut app, "Quit").as_deref(), Some("Ctrl+Q"));
    assert_eq!(
        shortcut_of(&mut app, "Command Palette").as_deref(),
        Some("Ctrl+Shift+P")
    );
    assert_eq!(shortcut_of(&mut app, "Play"), None);

    let mut keymap = app.world_mut().resource_mut::<OperationKeymap>();
    keymap.replace(
        StepTime::ID,
        &OperationArgs::new(),
        KeyChord::code(KeyCode::F8).with_shift(),
    );
    keymap.insert(KeyBinding::of::<PlayTime>(KeyChord::code(KeyCode::F7)));
    app.update();
    assert_eq!(shortcut_of(&mut app, "Step").as_deref(), Some("Shift+F8"));
    assert_eq!(shortcut_of(&mut app, "Play").as_deref(), Some("F7"));

    app.world_mut()
        .resource_mut::<OperationKeymap>()
        .remove(StepTime::ID, &OperationArgs::new());
    app.update();
    assert_eq!(shortcut_of(&mut app, "Step"), None);
}

fn press_ctrl_q(app: &mut App) {
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.press(KeyCode::ControlLeft);
    input.press(KeyCode::KeyQ);
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::KeyQ,
        logical_key: Key::Character("q".into()),
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: Entity::PLACEHOLDER,
    });
    app.update();
    let mut input = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    input.release_all();
    input.clear();
}

#[test]
fn ctrl_q_quits_only_while_the_editor_is_shown() {
    let mut app = test_app();
    app.update();
    press_ctrl_q(&mut app);
    assert_eq!(app.should_exit(), None);
    assert!(!app
        .world()
        .resource::<ActiveOperationContexts>()
        .is_active(EditorPlugin::KEY_CONTEXT));

    show_editor(&mut app);
    assert!(app
        .world()
        .resource::<ActiveOperationContexts>()
        .is_active(EditorPlugin::KEY_CONTEXT));
    press_ctrl_q(&mut app);
    assert_eq!(app.should_exit(), Some(AppExit::Success));
}

fn key_on_focus(app: &mut App, key_code: KeyCode, logical_key: Key) {
    let focused = app.world().resource::<InputFocus>().get().unwrap();
    let input = KeyboardInput {
        key_code,
        logical_key,
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window: focused,
    };
    app.world_mut()
        .trigger(FocusedInput::new(focused, input, focused));
    app.update();
}

fn palettes(app: &mut App) -> usize {
    let world = app.world_mut();
    world
        .query::<&Name>()
        .iter(world)
        .filter(|name| name.as_str() == "Command Palette")
        .count()
}

fn open_palette_from_help(app: &mut App) -> Entity {
    let help = open_menu(app, "Help");
    let item = app.world().resource::<InputFocus>().get().unwrap();
    assert_eq!(text_under(app.world(), item), "Command Palette");
    key_on_focus(app, KeyCode::Enter, Key::Enter);
    app.update();
    assert_eq!(palettes(app), 1);
    help
}

#[test]
fn the_help_menu_opens_the_command_palette_with_the_focus() {
    let mut app = test_app();
    show_editor(&mut app);
    let help = open_palette_from_help(&mut app);
    let input = app.world().resource::<InputFocus>().get().unwrap();
    assert!(app.world().get::<EditableText>(input).is_some());
    assert!(!menu_is_open(&app, help));

    key_on_focus(&mut app, KeyCode::Escape, Key::Escape);
    assert_eq!(palettes(&mut app), 0);
    let restored = app.world().resource::<InputFocus>().get().unwrap();
    assert!(app.world().get_entity(restored).is_ok());
    assert!(app.world().get::<FeathersMenuButton>(restored).is_some());

    open_palette_from_help(&mut app);
    let input = app.world().resource::<InputFocus>().get().unwrap();
    app.world_mut()
        .entity_mut(input)
        .insert(EditableText::new("quit"));
    app.update();
    key_on_focus(&mut app, KeyCode::Enter, Key::Enter);
    assert_eq!(palettes(&mut app), 0);
    assert_eq!(app.should_exit(), Some(AppExit::Success));
}

#[derive(Component, Default, Clone)]
struct CustomStatus;

#[derive(Component, Default, Clone)]
struct Toolbar;

fn custom_status() -> impl Scene {
    bsn! { Text("Custom") CustomStatus }
}

fn right_status() -> impl Scene {
    bsn! { Text("Right") }
}

fn toolbar_row() -> impl Scene {
    bsn! { Toolbar Node }
}

fn status_slot(app: &mut App, side: crate::EditorStatusSide) -> Option<Entity> {
    let world = app.world_mut();
    world
        .query::<(Entity, &crate::rows::EditorStatusSlot)>()
        .iter(world)
        .find(|(_, slot)| slot.0 == side)
        .map(|(entity, _)| entity)
}

fn status_texts(app: &mut App, side: crate::EditorStatusSide) -> Vec<String> {
    let Some(slot) = status_slot(app, side) else {
        return Vec::new();
    };
    let world = app.world();
    world
        .get::<Children>(slot)
        .into_iter()
        .flatten()
        .map(|&item| text_under(world, item))
        .collect()
}

#[test]
fn status_items_take_their_side_and_order_and_built_ins_can_be_removed() {
    let mut app = test_app_with(|app| {
        app.add_editor_status_item(
            "app.custom",
            crate::EditorStatusItem::left(5, custom_status),
        )
        .add_editor_status_item("app.right", crate::EditorStatusItem::right(0, right_status));
    });
    show_editor(&mut app);
    *app.world_mut().resource_mut::<InspectorMode>() = InspectorMode::Preview;
    app.update();
    assert_eq!(
        status_texts(&mut app, crate::EditorStatusSide::Left),
        ["Preview mode", "Custom", ""]
    );
    assert_eq!(
        status_texts(&mut app, crate::EditorStatusSide::Right),
        ["Right"]
    );
    let custom = single::<With<CustomStatus>>(&mut app);

    app.remove_editor_status_item(crate::EditorStatusItems::MODE)
        .remove_editor_status_item(crate::EditorStatusItems::FRAME_TIME);
    app.update();
    assert_eq!(
        status_texts(&mut app, crate::EditorStatusSide::Left),
        ["Custom"]
    );
    assert_eq!(single::<With<CustomStatus>>(&mut app), custom);
    let world = app.world_mut();
    assert_eq!(world.query::<&StatusMode>().iter(world).count(), 0);

    app.world_mut()
        .resource_mut::<crate::EditorStatusItems>()
        .move_item("app.custom", crate::EditorStatusSide::Right, 10);
    app.update();
    assert_eq!(
        status_texts(&mut app, crate::EditorStatusSide::Right),
        ["Right", "Custom"]
    );
    assert!(status_texts(&mut app, crate::EditorStatusSide::Left).is_empty());
}

fn row_keys(app: &mut App) -> (Vec<Entity>, Vec<Entity>) {
    let world = app.world_mut();
    let mut above = Vec::new();
    let mut below = Vec::new();
    for (entity, slot) in world
        .query::<(Entity, &crate::rows::EditorRowSlot)>()
        .iter(world)
    {
        let rows = world
            .get::<Children>(entity)
            .map(|children| children.to_vec())
            .unwrap_or_default();
        match slot.0 {
            crate::EditorRowPosition::Above => above = rows,
            crate::EditorRowPosition::Below => below = rows,
        }
    }
    (above, below)
}

#[test]
fn a_toolbar_row_sits_between_the_menu_bar_and_the_dock_and_rows_reorder() {
    let mut app = test_app_with(|app| {
        app.add_editor_row("app.toolbar", crate::EditorRow::above(10, toolbar_row));
    });
    show_editor(&mut app);
    let menu = menu_bar(&mut app);
    let toolbar = single::<With<Toolbar>>(&mut app);
    let (above, below) = row_keys(&mut app);
    assert_eq!(above, [menu, toolbar]);
    assert_eq!(below.len(), 1);
    let root = single::<With<EditorRoot>>(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let world = app.world();
    let top = world.get::<ChildOf>(menu).unwrap().parent();
    assert_eq!(world.get::<Children>(root).unwrap()[..2], [top, dock]);

    app.world_mut()
        .resource_mut::<crate::EditorRows>()
        .move_row("app.toolbar", crate::EditorRowPosition::Above, -10);
    app.update();
    assert_eq!(row_keys(&mut app).0, [toolbar, menu]);
    assert_eq!(
        app.world()
            .resource::<crate::EditorRows>()
            .keys(crate::EditorRowPosition::Above),
        ["app.toolbar", crate::EditorRows::MENU_BAR]
    );
}

#[test]
fn removing_the_status_bar_row_leaves_no_status_items() {
    let mut app = test_app();
    app.remove_editor_row(crate::EditorRows::STATUS_BAR);
    show_editor(&mut app);
    assert!(row_keys(&mut app).1.is_empty());
    let world = app.world_mut();
    assert_eq!(
        world.query::<&crate::EditorStatusBar>().iter(world).count(),
        0
    );
    assert_eq!(world.query::<&StatusMode>().iter(world).count(), 0);
    assert_eq!(world.query::<&StatusFrameRate>().iter(world).count(), 0);
    assert!(status_slot(&mut app, crate::EditorStatusSide::Left).is_none());
}

#[test]
fn menus_can_be_removed_and_moved_and_keep_the_default_order_otherwise() {
    let mut app = test_app();
    show_editor(&mut app);
    let titles = |app: &mut App| -> Vec<String> {
        bar_menu_buttons(app)
            .into_iter()
            .map(|(title, _)| title)
            .collect()
    };
    assert_eq!(
        titles(&mut app),
        ["File", "Edit", "Panel", "Debug", "Project", "Help", "Editor"]
    );
    app.remove_editor_menu(EditorMenus::PROJECT);
    assert!(app
        .world_mut()
        .resource_mut::<EditorMenus>()
        .move_to(EditorMenus::PANEL, 3));
    app.update();
    assert_eq!(
        titles(&mut app),
        ["File", "Edit", "Debug", "Panel", "Help", "Editor"]
    );
    let world = app.world_mut();
    assert_eq!(world.query::<&EditorPanelMenu>().iter(world).count(), 1);

    app.remove_editor_menu(EditorMenus::PANEL);
    app.update();
    assert_eq!(
        titles(&mut app),
        ["File", "Edit", "Debug", "Help", "Editor"]
    );
    let world = app.world_mut();
    assert_eq!(world.query::<&EditorPanelMenu>().iter(world).count(), 0);
}

#[test]
fn the_editor_panel_menu_ends_with_reset_layout_after_a_separator() {
    let mut app = test_app();
    show_editor(&mut app);
    let panel = single::<With<EditorPanelMenu>>(&mut app);
    let world = app.world();
    let reset = descendants(world, panel)
        .into_iter()
        .find(|&entity| {
            world.get::<bevy_operations::RunOperation>(entity)
                == Some(&bevy_operations::RunOperation::new::<
                    bevy_inspector::ResetLayout,
                >())
        })
        .unwrap();
    let popup = world.get::<ChildOf>(reset).unwrap().parent();
    let items = world.get::<Children>(popup).unwrap();
    let [.., divider, last] = items[..] else {
        panic!("{items:?}");
    };
    assert_eq!(last, reset);
    assert!(world.get::<FeathersMenuDivider>(divider).is_some());
}

#[cfg(feature = "settings")]
#[test]
fn a_settings_app_name_adds_the_settings_plugin_after_the_inspector() {
    let dir = std::env::temp_dir().join(alloc::format!(
        "bevy_editor_settings_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorDefaultPanelsPlugin,
        EditorPlugin {
            settings_app_name: Some(dir.to_str().unwrap().into()),
        },
    ));
    assert!(app.is_plugin_added::<bevy_settings::SettingsPlugin>());
    assert!(app
        .world()
        .contains_resource::<bevy_inspector::settings::SavedLayouts>());
    assert!(app
        .world()
        .contains_resource::<bevy_operations::SavedKeyBindings>());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_a_row_that_holds_the_focus_clears_it() {
    let mut app = test_app();
    show_editor(&mut app);
    let mode = single::<With<StatusMode>>(&mut app);
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(mode, bevy_input_focus::FocusCause::Navigated);
    let toolbar = app.world_mut().spawn(Toolbar).id();
    app.remove_editor_row(crate::EditorRows::STATUS_BAR);
    app.update();
    assert_eq!(app.world().resource::<InputFocus>().get(), None);
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(toolbar, bevy_input_focus::FocusCause::Navigated);
    app.remove_editor_row(crate::EditorRows::MENU_BAR);
    app.update();
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(toolbar));
}

#[test]
fn moving_a_panel_to_the_edge_of_its_own_default_group_is_unavailable_and_changes_nothing() {
    let mut app = test_app_with(|app| {
        app.add_plugins(InspectorObserversPlugin);
    });
    show_editor(&mut app);
    let dock = single::<With<InspectorDock>>(&mut app);
    let tree = app.world().get::<DockTree>(dock).unwrap().clone();
    for (key, edge) in [
        (InspectorPanels::ENTITIES, DockEdge::Left),
        (InspectorPanels::DETAILS, DockEdge::Right),
        (InspectorPanels::OBSERVERS, DockEdge::Bottom),
    ] {
        let world = app.world_mut();
        let args = MovePanel::args(key, edge);
        assert!(
            !world
                .is_operation_available_with(MovePanel::ID, args.clone())
                .unwrap(),
            "{key}"
        );
        assert_eq!(
            world
                .operation_unavailable_reason(MovePanel::ID, args.clone())
                .unwrap()
                .as_deref(),
            Some("Already there"),
            "{key}"
        );
        assert!(world.run_operation_by_id_with(MovePanel::ID, args).is_err());
        app.update();
        assert_eq!(app.world().get::<DockTree>(dock), Some(&tree), "{key}");
    }
}
