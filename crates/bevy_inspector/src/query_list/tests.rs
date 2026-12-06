use super::*;
use crate::{
    entity_tree::InspectorUi, operations::COMPONENT_CONTEXT, InspectableEntity,
    InspectorPanelPlacement, OpenInspectorPanel,
};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_clipboard::{Clipboard, ClipboardRead};
use bevy_ecs::{component::ComponentInfo, name::Name, resource::Resource};
use bevy_feathers::controls::FeathersTreeItemHeader;
use bevy_math::Vec2;
use bevy_operations::{
    Operation, OperationArgs, OperationContextMenu, OperationContextMenus, OperationMenuEntry,
    OperationMenuItem, OperationResult, OperationsWorldExt, ShowOperationContextMenu,
};
use bevy_ui_widgets::{ContextMenuRequest, DockEdge};

use super::operations::{CopyEntityId, QueryEntitiesWith, QUERY_RESULT_CONTEXT};

#[derive(Component)]
struct Health;

#[derive(Component)]
struct Armor;

#[derive(Component)]
#[component(storage = "SparseSet")]
struct Stunned;

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorQueryPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app.world_mut().register_component::<Health>();
    app.world_mut().register_component::<Armor>();
    app.world_mut().register_component::<Stunned>();
    app
}

/// Spawns a panel body holding the terms, problems, status and note lines and a list.
fn spawn_list(app: &mut App) -> Entity {
    let world = app.world_mut();
    let body = world.spawn(InspectorUi).id();
    for line in 0..4 {
        let mut entity = world.spawn((
            Text::default(),
            Node {
                display: Display::None,
                ..Default::default()
            },
            ChildOf(body),
        ));
        match line {
            0 => entity.insert(QueryListTerms),
            1 => entity.insert(QueryListProblems),
            2 => entity.insert(QueryListStatus),
            _ => entity.insert(QueryListNote),
        };
    }
    world
        .spawn((
            InspectorQueryList::default(),
            SelectedTreeItem::default(),
            ChildOf(body),
        ))
        .observe(query_row_selected)
        .id()
}

fn sync(app: &mut App) {
    app.world_mut().resource_mut::<QueryListSync>().set_dirty();
    app.update();
}

fn type_query(app: &mut App, text: &str) {
    app.world_mut().resource_mut::<QueryListText>().0 = text.into();
    app.update();
    sync(app);
}

fn rows(app: &App, list: Entity) -> Vec<Entity> {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .map(|children| {
            children
                .iter()
                .copied()
                .filter(|row| app.world().get::<InspectorQueryRow>(*row).is_some())
                .collect()
        })
        .unwrap_or_default()
}

fn listed(app: &App, list: Entity) -> Vec<Entity> {
    rows(app, list)
        .into_iter()
        .map(|row| app.world().get::<InspectorQueryRow>(row).unwrap().entity)
        .collect()
}

fn row_of(app: &App, list: Entity, entity: Entity) -> Entity {
    rows(app, list)
        .into_iter()
        .find(|row| app.world().get::<InspectorQueryRow>(*row).unwrap().entity == entity)
        .unwrap()
}

fn label_of(app: &App, row: Entity) -> String {
    let label = descendant_with::<QueryRowLabel>(app.world(), row).unwrap();
    app.world()
        .get::<InspectorRowLabel>(label)
        .unwrap()
        .text
        .clone()
}

fn line<C: Component>(app: &App, list: Entity) -> Option<String> {
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let line = descendant_with::<C>(app.world(), body).unwrap();
    (app.world().get::<Node>(line).unwrap().display == Display::Flex)
        .then(|| app.world().get::<Text>(line).unwrap().0.clone())
}

fn builds(app: &App, list: Entity) -> usize {
    app.world().get::<ListedQuery>(list).unwrap().builds
}

#[test]
fn an_empty_input_shows_the_hint_and_builds_no_query() {
    let mut app = test_app();
    app.world_mut().spawn(Health);
    let list = spawn_list(&mut app);
    sync(&mut app);
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some(EMPTY_HINT)
    );
    assert_eq!(line::<QueryListTerms>(&app, list), None);
    assert_eq!(line::<QueryListProblems>(&app, list), None);
    assert!(rows(&app, list).is_empty());
    let listed_query = app.world().get::<ListedQuery>(list).unwrap();
    assert!(listed_query.built.is_none() && listed_query.names.is_none());
    assert_eq!(builds(&app, list), 0);

    type_query(&mut app, "   ");
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some(EMPTY_HINT)
    );
    assert_eq!(builds(&app, list), 0);
}

#[test]
fn terms_list_the_matching_entities_by_index_with_their_labels_and_ids() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let world = app.world_mut();
    let knight = world.spawn((Name::new("Knight"), Health, Armor)).id();
    let rat = world.spawn(Health).id();
    world.spawn(Armor);
    let ghost = world.spawn((Name::new("Ghost"), Health, Stunned)).id();
    let panel_row = world.spawn((Health, ChildOf(list))).id();
    type_query(&mut app, "Health");

    assert_eq!(listed(&app, list), [knight, rat, ghost]);
    assert!(!listed(&app, list).contains(&panel_row));
    assert_eq!(
        label_of(&app, row_of(&app, list, knight)),
        alloc::format!("Knight ({knight})")
    );
    let rat_label = entity_label(app.world(), None, rat);
    let expected = match rat_label == rat.to_string() {
        true => rat_label,
        false => alloc::format!("{rat_label} ({rat})"),
    };
    assert_eq!(label_of(&app, row_of(&app, list, rat)), expected);
    assert_eq!(
        line::<QueryListTerms>(&app, list).as_deref(),
        Some("with Health")
    );
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some("3 entities match")
    );

    type_query(&mut app, "health !ARMOR stunned");
    assert_eq!(listed(&app, list), [ghost]);
    assert_eq!(
        line::<QueryListTerms>(&app, list).as_deref(),
        Some("with Health, Stunned; without Armor")
    );
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some("1 entity matches")
    );
}

#[test]
fn an_unresolved_term_shows_its_problem_and_lists_nothing() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut().spawn(Health);
    type_query(&mut app, "Health");
    assert_eq!(rows(&app, list).len(), 1);

    type_query(&mut app, "Health !Zebra");
    assert!(rows(&app, list).is_empty());
    assert_eq!(
        line::<QueryListProblems>(&app, list).as_deref(),
        Some("\"!Zebra\" matches no component")
    );
    assert_eq!(
        line::<QueryListTerms>(&app, list).as_deref(),
        Some("with Health")
    );
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some(UNRESOLVED_NOTE)
    );
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let problems = descendant_with::<QueryListProblems>(app.world(), body).unwrap();
    assert!(app.world().get::<Node>(problems).is_some());

    type_query(&mut app, "Health");
    assert_eq!(line::<QueryListProblems>(&app, list), None);
    assert_eq!(rows(&app, list).len(), 1);
}

#[test]
fn a_refresh_keeps_rows_and_follows_spawns_despawns_and_renames() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let first = app.world_mut().spawn((Name::new("First"), Health)).id();
    let second = app.world_mut().spawn((Name::new("Second"), Health)).id();
    type_query(&mut app, "Health");
    let first_row = row_of(&app, list, first);
    let second_row = row_of(&app, list, second);

    let third = app.world_mut().spawn((Name::new("Third"), Health)).id();
    app.world_mut().despawn(first);
    app.world_mut()
        .entity_mut(second)
        .insert(Name::new("Renamed"));
    sync(&mut app);

    assert_eq!(listed(&app, list), [second, third]);
    assert_eq!(row_of(&app, list, second), second_row);
    assert!(app.world().get_entity(first_row).is_err());
    assert_eq!(
        label_of(&app, second_row),
        alloc::format!("Renamed ({second})")
    );
    assert_eq!(builds(&app, list), 1);
}

#[test]
fn matches_past_the_limit_are_counted() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut()
        .get_mut::<InspectorQueryList>(list)
        .unwrap()
        .max_rows = 3;
    let spawned: Vec<Entity> = (0..5).map(|_| app.world_mut().spawn(Health).id()).collect();
    type_query(&mut app, "Health");
    assert_eq!(listed(&app, list), spawned[..3]);
    assert_eq!(
        line::<QueryListStatus>(&app, list).as_deref(),
        Some("5 entities match, the first 3 shown")
    );
}

#[test]
fn the_query_is_built_again_only_when_its_components_change() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut().spawn(Health);
    type_query(&mut app, "Health");
    assert_eq!(builds(&app, list), 1);
    type_query(&mut app, " health  Health ");
    sync(&mut app);
    assert_eq!(builds(&app, list), 1);
    type_query(&mut app, "Health !Armor");
    assert_eq!(builds(&app, list), 2);
    type_query(&mut app, "Health !Zebra");
    type_query(&mut app, "Health !Armor");
    assert_eq!(builds(&app, list), 2);
    type_query(&mut app, "Health");
    assert_eq!(builds(&app, list), 3);
}

#[test]
fn typing_resolves_the_terms_at_once_and_lists_on_the_paced_refresh() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let plain = app.world_mut().spawn(Health).id();
    let armored = app.world_mut().spawn((Health, Armor)).id();
    type_query(&mut app, "Health");
    assert_eq!(listed(&app, list), [plain, armored]);

    app.world_mut().resource_mut::<QueryListText>().0 = "Health !Armor".into();
    app.update();
    assert_eq!(
        line::<QueryListTerms>(&app, list).as_deref(),
        Some("with Health; without Armor")
    );
    assert_eq!(builds(&app, list), 1);
    assert_eq!(listed(&app, list), [plain, armored]);

    app.world_mut().resource_mut::<QueryListText>().0 = "Health !Zeb".into();
    app.update();
    assert_eq!(
        line::<QueryListProblems>(&app, list).as_deref(),
        Some("\"!Zeb\" matches no component")
    );
    assert!(rows(&app, list).is_empty());

    app.world_mut().resource_mut::<QueryListText>().0 = "Health !Armor".into();
    app.update();
    sync(&mut app);
    assert_eq!(listed(&app, list), [plain]);
    assert_eq!(builds(&app, list), 2);
}

#[test]
fn a_shown_list_with_an_empty_input_changes_nothing_between_refreshes() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut().spawn(Health);
    type_query(&mut app, "Health");
    type_query(&mut app, "");
    sync(&mut app);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let archetype = app.world().entity(list).location().archetype_id;
    let before = app.world_mut().change_tick();
    for _ in 0..4 {
        sync(&mut app);
    }
    let now = app.world_mut().change_tick();
    let world = app.world();
    assert_eq!(world.entity(list).location().archetype_id, archetype);
    let mut entities = alloc::vec![body];
    entities.extend(world.get::<Children>(body).unwrap().iter());
    entities.extend(rows(&app, list));
    for entity in entities {
        let entity = world.entity(entity);
        for &id in entity.archetype().components() {
            let ticks = entity.get_change_ticks_by_id(id).unwrap();
            assert!(
                !ticks.is_changed(before, now),
                "{:?} changed on {}",
                world.components().get_info(id).map(ComponentInfo::name),
                entity.id()
            );
        }
    }
}

#[test]
fn query_entities_with_this_names_either_of_two_same_named_components() {
    mod game {
        #[derive(bevy_ecs::component::Component, bevy_reflect::Reflect)]
        #[type_path = "game"]
        pub struct Health;
    }
    mod my_game {
        #[derive(bevy_ecs::component::Component, bevy_reflect::Reflect)]
        #[type_path = "my::game"]
        pub struct Health;
    }
    let mut app = test_app();
    app.init_resource::<AppTypeRegistry>();
    app.register_type::<game::Health>()
        .register_type::<my_game::Health>();
    let first = app.world_mut().spawn(game::Health).id();
    let second = app.world_mut().spawn(my_game::Health).id();
    let list = spawn_list(&mut app);
    for (path, entity) in [("game::Health", first), ("my::game::Health", second)] {
        app.world_mut()
            .run_operation_with::<QueryEntitiesWith>(QueryEntitiesWith::args(path))
            .unwrap();
        assert_eq!(app.world().resource::<QueryListText>().0, path);
        app.update();
        sync(&mut app);
        assert_eq!(listed(&app, list), [entity]);
    }
}

#[test]
fn a_term_resolves_once_its_component_is_registered() {
    #[derive(Component)]
    struct Late;
    let mut app = test_app();
    let list = spawn_list(&mut app);
    type_query(&mut app, "Late");
    assert_eq!(
        line::<QueryListProblems>(&app, list).as_deref(),
        Some("\"Late\" matches no component")
    );
    let late = app.world_mut().spawn(Late).id();
    sync(&mut app);
    assert_eq!(line::<QueryListProblems>(&app, list), None);
    assert_eq!(listed(&app, list), [late]);
}

#[test]
fn a_hidden_list_runs_nothing() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut().spawn(Health);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    app.world_mut().entity_mut(body).insert(Visibility::Hidden);
    type_query(&mut app, "Health");
    sync(&mut app);
    assert!(app.world().get::<ListedQuery>(list).is_none());
    assert!(rows(&app, list).is_empty());

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();
    assert_eq!(rows(&app, list).len(), 1);
}

#[test]
fn the_input_shows_text_set_by_the_app_and_typing_sets_the_text() {
    let mut app = test_app();
    app.add_plugins(bevy_text::TextPlugin);
    let input = app
        .world_mut()
        .spawn((QueryListInput, EditableText::default()))
        .observe(query_text_changed)
        .id();
    app.update();
    type_query(&mut app, "Health !Armor");
    assert_eq!(
        app.world().get::<EditableText>(input).unwrap().value(),
        "Health !Armor"
    );
    type_query(&mut app, "");
    assert_eq!(app.world().get::<EditableText>(input).unwrap().value(), "");

    app.world_mut()
        .get_mut::<EditableText>(input)
        .unwrap()
        .queue_edit(TextEdit::Insert("Stunned".into()));
    app.update();
    assert_eq!(app.world().resource::<QueryListText>().0, "Stunned");
}

#[test]
fn clicking_a_row_selects_its_entity_and_the_selection_marks_its_row() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let first = app.world_mut().spawn(Health).id();
    let second = app.world_mut().spawn(Health).id();
    type_query(&mut app, "Health");

    let row = row_of(&app, list, first);
    app.world_mut().trigger(ValueChange {
        source: list,
        value: Some(row),
        is_final: true,
    });
    app.update();
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(first, InspectorSource::Local))
    );

    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(second, InspectorSource::Local));
    app.update();
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(row_of(&app, list, second))
    );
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
fn the_row_menu_selects_or_copies_the_entity_id() {
    let mut app = test_app();
    app.init_resource::<Menus>().init_resource::<Clipboard>();
    app.add_observer(
        |show: On<ShowOperationContextMenu>, mut menus: ResMut<Menus>| {
            menus.0.push(show.items.clone());
        },
    );
    let list = spawn_list(&mut app);
    let entity = app.world_mut().spawn(Health).id();
    type_query(&mut app, "Health");
    let header =
        descendant_with::<FeathersTreeItemHeader>(app.world(), row_of(&app, list, entity)).unwrap();
    assert_eq!(
        app.world()
            .get::<OperationContextMenu>(header)
            .unwrap()
            .context,
        QUERY_RESULT_CONTEXT
    );
    assert_eq!(menu_labels(&mut app, header), ["Select", "Copy Entity Id"]);

    let world = app.world_mut();
    let args = OperationArgs::new().with("entity", entity);
    assert_eq!(
        world
            .run_operation_with::<CopyEntityId>(args.clone())
            .unwrap(),
        OperationResult::Finished
    );
    let ClipboardRead::Ready(Ok(text)) = world.resource_mut::<Clipboard>().fetch_text() else {
        panic!("the clipboard holds no text");
    };
    assert_eq!(text, entity.to_string());
    world.despawn(entity);
    assert_eq!(
        world
            .operation_unavailable_reason(CopyEntityId::ID, args)
            .unwrap(),
        Some("The entity no longer exists".into())
    );
}

#[test]
fn query_entities_with_this_sets_the_term_and_opens_the_panel() {
    #[derive(Resource, Default)]
    struct Opened(Vec<String>);
    let mut app = test_app();
    app.init_resource::<Opened>();
    app.add_observer(|open: On<OpenInspectorPanel>, mut opened: ResMut<Opened>| {
        opened.0.push(open.key.clone());
    });
    assert!(app
        .world()
        .resource::<OperationContextMenus>()
        .entries(COMPONENT_CONTEXT)
        .iter()
        .any(|entry| matches!(
            entry,
            OperationMenuEntry::Operation { id, .. } if id == QueryEntitiesWith::ID
        )));

    let world = app.world_mut();
    let health = world.component_id::<Health>().unwrap();
    let path = crate::details_panel::ComponentKey::of(world, health)
        .0
        .to_string();
    assert_eq!(
        world
            .run_operation_with::<QueryEntitiesWith>(QueryEntitiesWith::args(path))
            .unwrap(),
        OperationResult::Finished
    );
    assert_eq!(world.resource::<QueryListText>().0, "Health");
    assert_eq!(world.resource::<Opened>().0, [InspectorPanels::QUERY]);
    assert_eq!(
        world
            .operation_unavailable_reason(
                QueryEntitiesWith::ID,
                QueryEntitiesWith::args("no::Such")
            )
            .unwrap(),
        Some("No component has this type path".into())
    );
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note_and_no_rows() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.world_mut().spawn(Health);
    type_query(&mut app, "Health");
    assert_eq!(rows(&app, list).len(), 1);
    assert_eq!(line::<QueryListNote>(&app, list), None);

    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    sync(&mut app);
    assert!(rows(&app, list).is_empty());
    assert_eq!(
        line::<QueryListNote>(&app, list).as_deref(),
        Some(LOCAL_ONLY_NOTE)
    );
}

/// Opens the query list in the current presentation of `app`, types a query for an entity named
/// "Probe", and returns the list after a refresh, checking that the probe is its only row.
pub(crate) fn opened_list(app: &mut App) -> Entity {
    #[derive(Component)]
    struct Probe;
    let probe = app.world_mut().spawn((Name::new("Probe"), Probe)).id();
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::QUERY));
    app.update();
    app.world_mut().resource_mut::<QueryListText>().0 = "Probe".into();
    sync(app);
    let world = app.world_mut();
    let list = world
        .query_filtered::<Entity, With<InspectorQueryList>>()
        .single(world)
        .unwrap();
    assert_eq!(listed(app, list), [probe]);
    list
}

#[test]
fn the_panel_joins_the_bottom_edge_and_shows_in_the_overlay() {
    let panel = InspectorPanel::query();
    assert_eq!(panel.title(), "Query");
    assert_eq!(
        *panel.placement(),
        InspectorPanelPlacement::edge(DockEdge::Bottom)
    );

    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorQueryPlugin);
    crate::overlay::tests::press(&mut app);
    let list = opened_list(&mut app);
    let probe = listed(&app, list)[0];

    let row = row_of(&app, list, probe);
    app.world_mut().trigger(ValueChange {
        source: list,
        value: Some(row),
        is_final: true,
    });
    app.update();
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(probe, InspectorSource::Local))
    );
}
