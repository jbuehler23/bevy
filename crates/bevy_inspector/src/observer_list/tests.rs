use super::*;
use crate::{entity_tree::InspectorUi, observers::observer_record, InspectorPanelPlacement};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_ecs::{
    component::Component,
    event::{EntityEvent, Event},
    lifecycle::Add,
    name::Name,
};
use bevy_math::Vec2;
use bevy_operations::{OperationMenuItem, OperationsWorldExt};
use bevy_ui_widgets::DockEdge;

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

pub(crate) fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorObserversPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app
}

fn spawn_list(app: &mut App) -> Entity {
    let panel = app.world_mut().spawn(InspectorUi).id();
    app.world_mut()
        .spawn((
            InspectorObserverList::default(),
            SelectedTreeItem::default(),
            ChildOf(panel),
        ))
        .observe(inspector_observer_selected)
        .id()
}

fn show_engine(app: &mut App) {
    app.world_mut()
        .resource_mut::<ObserverListFilter>()
        .hide_engine = false;
}

fn sync(app: &mut App) {
    app.world_mut()
        .resource_mut::<ObserverListSync>()
        .set_dirty();
    app.update();
}

fn set_filter(app: &mut App, query: &str) {
    app.world_mut().resource_mut::<ObserverListFilter>().query = query.into();
    app.update();
}

fn shown(app: &App, list: Entity) -> Vec<Entity> {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .map(|children| {
            children
                .iter()
                .filter_map(|row| Some(app.world().get::<InspectorObserverRow>(*row)?.observer))
                .collect()
        })
        .unwrap_or_default()
}

fn row_of(app: &App, list: Entity, observer: Entity) -> Entity {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .unwrap()
        .iter()
        .copied()
        .find(|row| {
            app.world()
                .get::<InspectorObserverRow>(*row)
                .is_some_and(|row| row.observer == observer)
        })
        .unwrap()
}

fn counts(app: &App, list: Entity) -> ObserverListCounts {
    *app.world().get::<ObserverListCounts>(list).unwrap()
}

fn refreshes(app: &App, list: Entity) -> usize {
    app.world()
        .get::<ListedObservers>(list)
        .map_or(0, |listed| listed.refreshes)
}

/// The observers of `ours` in the order the list shows them.
fn listed_of(app: &App, list: Entity, ours: &[Entity]) -> Vec<Entity> {
    shown(app, list)
        .into_iter()
        .filter(|observer| ours.contains(observer))
        .collect()
}

struct Observed {
    explode: Entity,
    health: Entity,
    pings: Entity,
    player: Entity,
    bells: Vec<Entity>,
}

impl Observed {
    fn all(&self) -> [Entity; 3] {
        [self.explode, self.health, self.pings]
    }
}

pub(crate) fn spawn_observers(app: &mut App) -> Entity {
    spawn_observed(app).explode
}

fn spawn_observed(app: &mut App) -> Observed {
    let world = app.world_mut();
    let explode = world.add_observer(on_explode).id();
    let player = world.spawn(Name::new("Player")).id();
    world.entity_mut(player).observe(on_health_added);
    let health = world.get::<ObservedBy>(player).unwrap().get()[0];
    let bells: Vec<Entity> = (0..3)
        .map(|i| world.spawn(Name::new(format!("Bell {i}"))).id())
        .collect();
    let pings = world
        .spawn(Observer::new(on_ping).with_entities(bells.iter().copied()))
        .id();
    world.flush();
    Observed {
        explode,
        health,
        pings,
        player,
        bells,
    }
}

fn label_text(app: &App, label: Entity) -> String {
    app.world()
        .get::<InspectorRowLabel>(label)
        .unwrap()
        .text
        .clone()
}

#[test]
fn rows_are_sorted_by_system_name_and_follow_spawned_and_despawned_observers() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    assert_eq!(
        listed_of(&app, list, &observed.all()),
        [observed.explode, observed.health, observed.pings]
    );
    let row = row_of(&app, list, observed.health);
    let label = row_label_entity(app.world(), row).unwrap();
    assert_eq!(label_text(&app, label), "on_health_added");
    let detail = detail_label(app.world(), row).unwrap();
    assert_eq!(label_text(&app, detail), "Add (Health) -> Player");
    let header = row_header(app.world(), row).unwrap();
    let tooltip = &app.world().get::<Tooltip>(header).unwrap().text;
    assert!(tooltip.contains("Event: bevy_ecs::lifecycle::Add"));
    assert!(tooltip.contains(&format!("Target: Player ({})", observed.player)));

    let ping_row = row_of(&app, list, observed.pings);
    let before = shown(&app, list);
    sync(&mut app);
    assert_eq!(shown(&app, list), before);
    assert_eq!(row_of(&app, list, observed.pings), ping_row);

    let late = app.world_mut().add_observer(on_explode).id();
    app.world_mut().despawn(observed.pings);
    app.world_mut().flush();
    sync(&mut app);
    assert_eq!(
        listed_of(
            &app,
            list,
            &[observed.explode, late, observed.health, observed.pings]
        ),
        [observed.explode, late, observed.health]
    );
}

#[test]
fn the_filter_narrows_by_system_event_component_and_target() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    set_filter(&mut app, "on_explode");
    assert_eq!(listed_of(&app, list, &observed.all()), [observed.explode]);
    let label = row_label_entity(app.world(), row_of(&app, list, observed.explode)).unwrap();
    let matched = &app.world().get::<InspectorRowLabel>(label).unwrap().matched;
    assert_eq!(*matched, (0..10).collect::<Vec<_>>());

    set_filter(&mut app, "Ping");
    assert_eq!(listed_of(&app, list, &observed.all()), [observed.pings]);

    set_filter(&mut app, "(Health)");
    assert_eq!(listed_of(&app, list, &observed.all()), [observed.health]);

    set_filter(&mut app, "Bell 2");
    assert_eq!(listed_of(&app, list, &observed.all()), [observed.pings]);

    set_filter(&mut app, &ObserverQuery::watching(observed.player));
    assert_eq!(shown(&app, list), [observed.health]);

    set_filter(&mut app, &format!("watches:{}", observed.bells[1].index()));
    assert_eq!(shown(&app, list), [observed.pings]);

    set_filter(&mut app, "");
    assert_eq!(listed_of(&app, list, &observed.all()), observed.all());
}

#[test]
fn the_count_line_says_how_many_are_listed_filtered_and_hidden() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    let hidden = counts(&app, list);
    assert_eq!(hidden.listed, 0);
    assert!(hidden.engine >= 3);
    assert!(shown(&app, list).is_empty());

    show_engine(&mut app);
    app.update();
    let all = counts(&app, list);
    assert_eq!(all.engine, 0);
    assert_eq!(all.listed, hidden.engine);
    assert_eq!(all.filtered, 0);

    set_filter(&mut app, &ObserverQuery::watching(observed.player));
    let filtered = counts(&app, list);
    assert_eq!(filtered.listed, 1);
    assert_eq!(filtered.filtered, all.listed - 1);
    assert_eq!(all.inspector, 1);
    assert_eq!(
        filtered.to_string(),
        format!("1 observer, {} filtered", all.listed - 1)
    );

    set_filter(&mut app, "on_ping");
    assert_eq!(
        counts(&app, list).listed + counts(&app, list).filtered,
        all.listed
    );
    assert!(listed_of(&app, list, &observed.all()).contains(&observed.pings));

    app.world_mut()
        .get_mut::<InspectorObserverList>(list)
        .unwrap()
        .max_rows = 1;
    set_filter(&mut app, "");
    let capped = counts(&app, list);
    assert_eq!((capped.listed, capped.more), (1, all.listed - 1));
    assert_eq!(shown(&app, list).len(), 1);
    assert_eq!(
        capped.to_string(),
        format!("1 observer, {} more", all.listed - 1)
    );

    let hidden_by_default = ObserverListCounts {
        listed: 2,
        filtered: 1,
        engine: 30,
        inspector: 4,
        more: 0,
    };
    assert_eq!(
        hidden_by_default.to_string(),
        "2 observers, 1 filtered, 30 engine hidden"
    );
    assert_eq!(
        hidden_by_default.hidden_detail(),
        "30 engine observers hidden\n4 inspector observers hidden"
    );
}

#[test]
fn the_inspectors_own_observers_are_left_out() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    sync(&mut app);
    let before = counts(&app, list);
    let panel = app.world_mut().spawn(InspectorUi).id();
    let button = app.world_mut().spawn(ChildOf(panel)).id();
    app.world_mut().entity_mut(button).observe(on_ping);
    app.world_mut().flush();
    let own = app.world().get::<ObservedBy>(button).unwrap().get()[0];
    sync(&mut app);

    assert!(!shown(&app, list).contains(&own));
    let after = counts(&app, list);
    assert_eq!(after.inspector, before.inspector + 1);
    assert_eq!(after.listed, before.listed);
    set_filter(&mut app, &ObserverQuery::watching(button));
    assert!(shown(&app, list).is_empty());
}

#[test]
fn a_watches_token_lists_engine_observers_too() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);
    assert!(shown(&app, list).is_empty());

    set_filter(&mut app, &ObserverQuery::watching(observed.player));
    assert_eq!(shown(&app, list), [observed.health]);
}

#[test]
fn a_hidden_list_does_no_work_until_it_is_shown() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    sync(&mut app);
    let parent = app.world().get::<ChildOf>(list).unwrap().parent();
    let before = refreshes(&app, list);
    assert!(before > 0);

    app.world_mut()
        .entity_mut(parent)
        .insert(Visibility::Hidden);
    let late = app.world_mut().add_observer(on_explode).id();
    for _ in 0..3 {
        sync(&mut app);
    }
    assert_eq!(refreshes(&app, list), before);
    assert!(!shown(&app, list).contains(&late));

    app.world_mut()
        .entity_mut(parent)
        .insert(Visibility::Inherited);
    app.update();
    assert_eq!(refreshes(&app, list), before + 1);
    assert!(shown(&app, list).contains(&late));
}

#[test]
fn clicking_a_row_selects_the_observer_and_its_despawn_clears_the_highlight() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    let row = row_of(&app, list, observed.pings);
    app.world_mut().trigger(ValueChange {
        source: list,
        value: Some(row),
        is_final: true,
    });
    app.update();
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(
            observed.pings,
            InspectorSource::Local
        ))
    );
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(row)
    );

    app.world_mut().despawn(observed.pings);
    sync(&mut app);
    assert_eq!(app.world().get::<SelectedTreeItem>(list).unwrap().0, None);
}

#[test]
fn select_target_selects_the_watched_entity_and_explains_a_global_observer() {
    let mut app = test_app();
    let observed = spawn_observed(&mut app);
    let world = app.world_mut();

    let result = world
        .run_operation_with::<SelectObserverTarget>(
            OperationArgs::new().with("entity", observed.health),
        )
        .unwrap();
    assert_eq!(result, OperationResult::Finished);
    assert_eq!(
        world.resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(
            observed.player,
            InspectorSource::Local
        ))
    );

    let global = OperationArgs::new().with("entity", observed.explode);
    assert!(!world
        .is_operation_available_with(SelectObserverTarget::ID, global.clone())
        .unwrap());
    assert_eq!(
        world
            .operation_unavailable_reason(SelectObserverTarget::ID, global)
            .unwrap(),
        Some(GLOBAL_OBSERVER_REASON.into())
    );

    let several = OperationArgs::new().with("entity", observed.pings);
    assert!(!world
        .is_operation_available_with(SelectObserverTarget::ID, several)
        .unwrap());
    world
        .run_operation_with::<SelectObserverTarget>(SelectObserverTarget::args(
            observed.pings,
            observed.bells[2],
        ))
        .unwrap();
    assert_eq!(
        world.resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(
            observed.bells[2],
            InspectorSource::Local
        ))
    );
}

#[derive(Resource, Default)]
struct Menus(Vec<Vec<OperationMenuItem>>);

fn menu_items(app: &mut App, header: Entity) -> Vec<OperationMenuItem> {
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
}

fn labels(items: &[OperationMenuItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            OperationMenuItem::Operation { label, .. } => label.clone(),
            OperationMenuItem::Separator => "-".into(),
            OperationMenuItem::Submenu { title, items } => {
                format!("{title} [{}]", labels(items).join(", "))
            }
        })
        .collect()
}

#[test]
fn the_row_menu_selects_the_observer_or_one_of_its_targets() {
    let mut app = test_app();
    app.init_resource::<Menus>();
    app.add_observer(
        |show: On<ShowOperationContextMenu>, mut menus: ResMut<Menus>| {
            menus.0.push(show.items.clone());
        },
    );
    let list = spawn_list(&mut app);
    show_engine(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    let header = row_header(app.world(), row_of(&app, list, observed.health)).unwrap();
    assert_eq!(
        labels(&menu_items(&mut app, header)),
        ["Select Observer", "Select Target"]
    );

    let header = row_header(app.world(), row_of(&app, list, observed.pings)).unwrap();
    let items = menu_items(&mut app, header);
    let bells: Vec<String> = observed
        .bells
        .iter()
        .enumerate()
        .map(|(i, bell)| format!("Bell {i} ({bell})"))
        .collect();
    assert_eq!(
        labels(&items),
        [
            "Select Observer".to_string(),
            format!("Select Target [{}]", bells.join(", "))
        ]
    );
    let OperationMenuItem::Submenu { items, .. } = &items[1] else {
        unreachable!();
    };
    let OperationMenuItem::Operation { run, .. } = &items[1] else {
        unreachable!();
    };
    assert_eq!(run.id, SelectEntity::ID);
    assert_eq!(run.args.get_entity("entity"), Some(observed.bells[1]));

    let header = row_header(app.world(), row_of(&app, list, observed.explode)).unwrap();
    let items = menu_items(&mut app, header);
    let OperationMenuItem::Operation { run, .. } = &items[1] else {
        unreachable!();
    };
    assert_eq!(run.id, SelectObserverTarget::ID);
    assert_eq!(
        app.world_mut()
            .operation_unavailable_reason(SelectObserverTarget::ID, run.args.clone())
            .unwrap(),
        Some(GLOBAL_OBSERVER_REASON.into())
    );
}

#[derive(Resource, Default)]
struct Opened(Vec<String>);

#[test]
fn show_observers_opens_the_panel_filtered_to_a_watched_entity() {
    let mut app = test_app();
    app.init_resource::<Opened>();
    app.add_observer(|open: On<OpenInspectorPanel>, mut opened: ResMut<Opened>| {
        opened.0.push(open.key.clone());
    });
    let observed = spawn_observed(&mut app);
    let world = app.world_mut();

    let result = world
        .run_operation_with::<ShowObservers>(ShowObservers::args(observed.bells[0]))
        .unwrap();
    assert_eq!(result, OperationResult::Finished);
    assert_eq!(
        world.resource::<ObserverListFilter>().query,
        format!("watches:{}", observed.bells[0])
    );
    assert_eq!(world.resource::<Opened>().0, [InspectorPanels::OBSERVERS]);

    let unwatched = world.spawn_empty().id();
    let args = ShowObservers::args(unwatched);
    assert!(!world
        .is_operation_available_with(ShowObservers::ID, args.clone())
        .unwrap());
    assert_eq!(
        world
            .operation_unavailable_reason(ShowObservers::ID, args)
            .unwrap(),
        Some("No observer watches this entity".into())
    );
}

#[test]
fn the_plugin_registers_the_panel_and_the_entity_menu_entry() {
    let app = test_app();
    let panels = app.world().resource::<InspectorPanels>();
    let panel = panels.get(InspectorPanels::OBSERVERS).unwrap();
    assert_eq!(panel.title(), "Observers");
    assert_eq!(
        panel.placement(),
        &InspectorPanelPlacement::edge(DockEdge::Bottom)
    );
    assert!(panel.icon().is_none());
    let entries = app
        .world()
        .resource::<OperationContextMenus>()
        .entries(ENTITY_CONTEXT);
    assert_eq!(
        entries.last(),
        Some(&OperationMenuEntry::operation::<ShowObservers>())
    );
}

#[test]
fn an_app_without_the_plugin_has_no_observer_panel() {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorPlugin,
    ));
    assert!(app
        .world()
        .resource::<InspectorPanels>()
        .get(InspectorPanels::OBSERVERS)
        .is_none());
    let entries = app
        .world()
        .resource::<OperationContextMenus>()
        .entries(ENTITY_CONTEXT);
    assert!(!entries.contains(&OperationMenuEntry::operation::<ShowObservers>()));
    let observer = app.world_mut().add_observer(on_explode).id();
    assert!(observer_record(app.world(), observer).is_some());
    assert!(observer_record(app.world(), Entity::PLACEHOLDER).is_none());
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note_and_no_rows() {
    let mut app = test_app();
    show_engine(&mut app);
    let body = app.world_mut().spawn(InspectorUi).id();
    let note = app
        .world_mut()
        .spawn((
            ObserverListNote,
            Node {
                display: Display::None,
                ..Default::default()
            },
            ChildOf(body),
        ))
        .id();
    let list = app
        .world_mut()
        .spawn((InspectorObserverList::default(), ChildOf(body)))
        .id();
    spawn_observed(&mut app);
    sync(&mut app);
    assert!(!shown(&app, list).is_empty());
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::None
    );

    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    sync(&mut app);
    assert!(shown(&app, list).is_empty());
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::Flex
    );
}

/// Opens the observer list in the current presentation of `app` and returns it after a refresh,
/// checking that its rows and count line are built.
pub(crate) fn opened_list(app: &mut App) -> Entity {
    show_engine(app);
    let observer = spawn_observers(app);
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::OBSERVERS));
    app.update();
    sync(app);
    let world = app.world_mut();
    let list = world
        .query_filtered::<Entity, With<InspectorObserverList>>()
        .single(world)
        .unwrap();
    assert!(shown(app, list).contains(&observer));
    let caption = sibling_with::<ObserverListCount>(app.world(), list).unwrap();
    assert_eq!(
        app.world().get::<Text>(caption).unwrap().0,
        counts(app, list).to_string()
    );
    list
}

#[test]
fn the_panel_shows_in_the_overlay() {
    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorObserversPlugin);
    crate::overlay::tests::press(&mut app);
    let list = opened_list(&mut app);
    assert!(app.world().entity(list).contains::<InspectorObserverList>());
    let world = app.world_mut();
    let toggle = world
        .query_filtered::<Entity, With<ObserverListEngineToggle>>()
        .single(world)
        .unwrap();
    assert!(!world.entity(toggle).contains::<Checked>());
    world.resource_mut::<ObserverListFilter>().hide_engine = true;
    app.update();
    assert!(app.world().entity(toggle).contains::<Checked>());

    let palette = |app: &App| -> Vec<String> {
        bevy_operations::OperationPalette::list(app.world())
            .into_iter()
            .map(|entry| entry.label)
            .collect()
    };
    assert!(palette(&app).contains(&"Close Panel: Observers".to_string()));
    crate::overlay::tests::close_panel(&mut app, InspectorPanels::OBSERVERS);
    assert!(palette(&app).contains(&"Open Panel: Observers".to_string()));
}

fn spawn_visible_list(app: &mut App) -> Entity {
    let list = spawn_list(app);
    show_engine(app);
    list
}

fn records_built(app: &App, list: Entity) -> usize {
    app.world()
        .get::<ListedObservers>(list)
        .unwrap()
        .records_built
}

#[test]
fn records_are_built_only_for_listed_rows() {
    let mut app = test_app();
    let list = spawn_visible_list(&mut app);
    let panel = app.world_mut().spawn(InspectorUi).id();
    for _ in 0..200 {
        let button = app.world_mut().spawn(ChildOf(panel)).id();
        app.world_mut().entity_mut(button).observe(on_ping);
        app.world_mut().add_observer(on_explode);
    }
    let observed = spawn_observed(&mut app);
    app.world_mut()
        .get_mut::<InspectorObserverList>(list)
        .unwrap()
        .max_rows = 5;
    sync(&mut app);

    let capped = counts(&app, list);
    assert!(capped.inspector >= 200);
    assert!(capped.more >= 200);
    assert_eq!(capped.listed, 5);
    assert_eq!(records_built(&app, list), 5);

    set_filter(&mut app, &ObserverQuery::watching(observed.bells[0]));
    assert_eq!(shown(&app, list), [observed.pings]);
    assert_eq!(records_built(&app, list), 1);

    app.world_mut()
        .resource_mut::<ObserverListFilter>()
        .hide_engine = true;
    set_filter(&mut app, "");
    assert_eq!(records_built(&app, list), 0);
    assert!(counts(&app, list).engine >= 203);
}

#[test]
fn without_names_rows_show_their_entity_events_and_targets_and_the_note_says_why() {
    let mut app = test_app();
    app.world_mut().resource_mut::<ObserverNames>().0 = false;
    let body = app.world_mut().spawn(InspectorUi).id();
    let note = app
        .world_mut()
        .spawn((
            ObserverListNote,
            Text::default(),
            Node::default(),
            ChildOf(body),
        ))
        .id();
    let toggle = app
        .world_mut()
        .spawn((ObserverListEngineToggle, Node::default(), ChildOf(body)))
        .id();
    let list = app
        .world_mut()
        .spawn((InspectorObserverList::default(), ChildOf(body)))
        .id();
    let button = app.world_mut().spawn(ChildOf(body)).id();
    app.world_mut().entity_mut(button).observe(on_ping);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    assert_eq!(app.world().get::<Text>(note).unwrap().0, NAMES_NOTE);
    assert_eq!(
        app.world().get::<Node>(note).unwrap().display,
        Display::Flex
    );
    assert_eq!(
        app.world().get::<Node>(toggle).unwrap().display,
        Display::None
    );
    let unnamed = counts(&app, list);
    assert_eq!(unnamed.engine, 0);
    assert_eq!(unnamed.inspector, 1);
    let rows = listed_of(&app, list, &observed.all());
    assert_eq!(rows, [observed.health, observed.pings, observed.explode]);
    let row = row_of(&app, list, observed.health);
    let label = row_label_entity(app.world(), row).unwrap();
    assert_eq!(
        label_text(&app, label),
        format!("Observer {}", observed.health)
    );
    let detail = detail_label(app.world(), row).unwrap();
    assert!(label_text(&app, detail).ends_with("-> Player"));
    assert!(label_text(&app, detail).starts_with("Add (Component "));
}

#[test]
fn every_shown_list_is_synced_and_a_hidden_one_is_skipped() {
    let mut app = test_app();
    let hidden = spawn_visible_list(&mut app);
    let parent = app.world().get::<ChildOf>(hidden).unwrap().parent();
    app.world_mut()
        .entity_mut(parent)
        .insert(Visibility::Hidden);
    let visible = spawn_list(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);

    assert!(shown(&app, visible).contains(&observed.pings));
    assert!(shown(&app, hidden).is_empty());
    assert_eq!(refreshes(&app, hidden), 0);
    assert!(refreshes(&app, visible) > 0);
}

#[test]
fn rows_follow_targets_changing_in_place() {
    let mut app = test_app();
    let list = spawn_visible_list(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);
    let health_row = row_of(&app, list, observed.health);
    let ping_row = row_of(&app, list, observed.pings);

    app.world_mut()
        .entity_mut(observed.player)
        .insert(Name::new("Hero"));
    let reused = crate::observers::tests::reuse_index(app.world_mut(), observed.bells[1]);
    sync(&mut app);

    assert_eq!(row_of(&app, list, observed.health), health_row);
    let detail = detail_label(app.world(), health_row).unwrap();
    assert_eq!(label_text(&app, detail), "Add (Health) -> Hero");
    let detail = detail_label(app.world(), ping_row).unwrap();
    assert_eq!(label_text(&app, detail), "Ping -> 2 entities");
    let header = row_header(app.world(), ping_row).unwrap();
    let menu = app.world().get::<ObserverRowMenu>(header).unwrap();
    let targets: Vec<Entity> = menu.targets.iter().map(|(entity, _)| *entity).collect();
    assert_eq!(targets, [observed.bells[0], observed.bells[2]]);
    let tooltip = &app.world().get::<Tooltip>(header).unwrap().text;
    assert!(!tooltip.contains(&observed.bells[1].to_string()));

    set_filter(&mut app, &ObserverQuery::watching(observed.bells[1]));
    assert!(shown(&app, list).is_empty());
    set_filter(&mut app, &format!("watches:{}", reused.index()));
    assert!(shown(&app, list).is_empty());
}

#[test]
fn select_target_on_a_target_despawned_after_the_menu_opened_is_unavailable() {
    let mut app = test_app();
    app.init_resource::<Menus>();
    app.add_observer(
        |show: On<ShowOperationContextMenu>, mut menus: ResMut<Menus>| {
            menus.0.push(show.items.clone());
        },
    );
    let list = spawn_visible_list(&mut app);
    let observed = spawn_observed(&mut app);
    sync(&mut app);
    let header = row_header(app.world(), row_of(&app, list, observed.pings)).unwrap();
    let items = menu_items(&mut app, header);
    let OperationMenuItem::Submenu { items, .. } = &items[1] else {
        unreachable!();
    };
    let OperationMenuItem::Operation { run, .. } = &items[1] else {
        unreachable!();
    };
    let run = run.clone();

    app.world_mut().despawn(observed.bells[1]);
    let world = app.world_mut();
    assert!(!world
        .is_operation_available_with(&run.id, run.args.clone())
        .unwrap());
    assert_eq!(
        world
            .operation_unavailable_reason(&run.id, run.args.clone())
            .unwrap(),
        Some("The entity no longer exists".into())
    );
    let args = SelectObserverTarget::args(observed.pings, observed.bells[1]);
    assert_eq!(
        world
            .operation_unavailable_reason(SelectObserverTarget::ID, args)
            .unwrap(),
        Some("The entity no longer exists".into())
    );
}

#[test]
fn an_observer_of_a_thousand_entities_has_a_bounded_tooltip_and_menu() {
    let mut app = test_app();
    app.init_resource::<Menus>();
    app.add_observer(
        |show: On<ShowOperationContextMenu>, mut menus: ResMut<Menus>| {
            menus.0.push(show.items.clone());
        },
    );
    let list = spawn_visible_list(&mut app);
    let targets: Vec<Entity> = (0..1000)
        .map(|_| app.world_mut().spawn_empty().id())
        .collect();
    let observer = app
        .world_mut()
        .spawn(Observer::new(on_ping).with_entities(targets.iter().copied()))
        .id();
    app.world_mut().flush();
    sync(&mut app);

    let row = row_of(&app, list, observer);
    let detail = detail_label(app.world(), row).unwrap();
    assert_eq!(label_text(&app, detail), "Ping -> 1000 entities");
    let header = row_header(app.world(), row).unwrap();
    let tooltip = &app.world().get::<Tooltip>(header).unwrap().text;
    assert_eq!(
        tooltip
            .lines()
            .filter(|line| line.starts_with("Target:"))
            .count(),
        11
    );
    assert!(tooltip.contains("Target: and 990 more"));
    let items = menu_items(&mut app, header);
    let OperationMenuItem::Submenu { items, .. } = &items[1] else {
        unreachable!();
    };
    assert_eq!(items.len(), 11);
    let OperationMenuItem::Operation { label, run } = items.last().unwrap() else {
        unreachable!();
    };
    assert_eq!(label, "and 990 more");
    assert_eq!(
        app.world_mut()
            .operation_unavailable_reason(&run.id, run.args.clone())
            .unwrap(),
        Some("Choose one of the entities it watches".into())
    );
}
