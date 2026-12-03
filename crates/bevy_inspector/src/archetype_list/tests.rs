use super::*;
use crate::{
    entity_tree::{InspectorEntityRow, InspectorUi},
    InspectableEntity, InspectorPanelPlacement,
};
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::visibility::Visibility;
use bevy_clipboard::{Clipboard, ClipboardRead};
use bevy_ecs::{name::Name, resource::Resource, world::Mut};
use bevy_editor_actions::{
    ActionArgs, ActionContextMenu, ActionContextMenus, ActionMenuEntry, ActionResult, EditorAction,
    EditorActionsWorldExt,
};
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusedInput, InputFocus, InputFocusVisible};
use bevy_ui_widgets::DockEdge;
use bevy_ui_widgets::{Tooltip, TreeView};

use super::actions::{
    CopyArchetypeComponents, ShowArchetype, ShowArchetypeEntities, ARCHETYPE_CONTEXT,
    ARCHETYPE_FIELD_CONTEXT, NO_ARCHETYPE_PANEL,
};

#[derive(Component)]
struct Health;

#[derive(Component)]
struct Armor;

#[derive(Component)]
#[component(storage = "SparseSet")]
struct Stunned;

#[derive(Component)]
struct Widget;

#[derive(Component)]
struct MessageHub;

#[derive(Component)]
struct Meshy;

#[derive(Resource, Default)]
struct Ledger;

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorArchetypesPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app
}

/// Spawns a panel body holding a count line, a note and a list.
fn spawn_list(app: &mut App) -> Entity {
    let world = app.world_mut();
    let body = world.spawn(InspectorUi).id();
    world.spawn((ArchetypeListCount, Text::default(), ChildOf(body)));
    world.spawn((
        ArchetypeListNote,
        Text::default(),
        Node {
            display: Display::None,
            ..Default::default()
        },
        ChildOf(body),
    ));
    world
        .spawn((
            InspectorArchetypeList::default(),
            SelectedTreeItem::default(),
            ChildOf(body),
        ))
        .observe(archetype_row_activated)
        .id()
}

fn sync(app: &mut App) {
    app.world_mut()
        .resource_mut::<ArchetypeListSync>()
        .set_dirty();
    app.update();
}

fn filter_mut(app: &mut App, list: Entity) -> Mut<'_, ArchetypeListFilter> {
    app.world_mut()
        .get_mut::<ArchetypeListFilter>(list)
        .unwrap()
}

fn set_query(app: &mut App, list: Entity, query: &str) {
    filter_mut(app, list).query = query.into();
    app.update();
}

fn shown(app: &App, list: Entity) -> Vec<ArchetypeId> {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .map(|children| {
            children
                .iter()
                .filter_map(|row| Some(app.world().get::<InspectorArchetypeRow>(*row)?.archetype))
                .collect()
        })
        .unwrap_or_default()
}

fn listed_of(app: &App, list: Entity, ours: &[ArchetypeId]) -> Vec<ArchetypeId> {
    shown(app, list)
        .into_iter()
        .filter(|id| ours.contains(id))
        .collect()
}

fn row_of(app: &App, list: Entity, id: ArchetypeId) -> Entity {
    app.world()
        .get::<Children>(rows_container(app.world(), list))
        .unwrap()
        .iter()
        .copied()
        .find(|row| {
            app.world()
                .get::<InspectorArchetypeRow>(*row)
                .is_some_and(|row| row.archetype == id)
        })
        .unwrap()
}

fn text_of<C: Component>(app: &App, root: Entity) -> String {
    let entity = descendant_with::<C>(app.world(), root).unwrap();
    app.world().get::<Text>(entity).unwrap().0.clone()
}

fn table_of(app: &App, row: Entity) -> String {
    let entity = descendant_with::<ArchetypeRowTable>(app.world(), row).unwrap();
    app.world().get::<TextSpan>(entity).unwrap().0.clone()
}

fn label_of(app: &App, row: Entity) -> InspectorRowLabel {
    let entity = descendant_with::<ArchetypeRowComponents>(app.world(), row).unwrap();
    app.world()
        .get::<InspectorRowLabel>(entity)
        .unwrap()
        .clone()
}

fn counts(app: &App, list: Entity) -> ArchetypeListCounts {
    *app.world().get::<ArchetypeListCounts>(list).unwrap()
}

fn archetype_of(app: &App, entity: Entity) -> ArchetypeId {
    app.world().entity(entity).location().archetype_id
}

struct Stored {
    health: ArchetypeId,
    armored: ArchetypeId,
    stunned: ArchetypeId,
    first_health: Entity,
}

impl Stored {
    fn all(&self) -> [ArchetypeId; 3] {
        [self.health, self.armored, self.stunned]
    }
}

/// Three entities with `Health`, two with `Health` and `Armor`, and one with `Health` and the
/// sparse-set `Stunned`.
fn spawn_stored(app: &mut App) -> Stored {
    let world = app.world_mut();
    let first_health = world.spawn(Health).id();
    world.spawn(Health);
    world.spawn(Health);
    let armored = world.spawn((Health, Armor)).id();
    world.spawn((Health, Armor));
    let stunned = world.spawn((Health, Stunned)).id();
    Stored {
        health: archetype_of(app, first_health),
        armored: archetype_of(app, armored),
        stunned: archetype_of(app, stunned),
        first_health,
    }
}

#[test]
fn rows_show_entity_counts_component_names_and_tables_sorted_by_entities() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);

    assert_eq!(
        listed_of(&app, list, &stored.all()),
        [stored.health, stored.armored, stored.stunned]
    );
    let row = row_of(&app, list, stored.armored);
    assert_eq!(text_of::<ArchetypeRowCount>(&app, row), "2");
    assert_eq!(label_of(&app, row).text, "Armor, Health");
    let table = app
        .world()
        .archetypes()
        .get(stored.armored)
        .unwrap()
        .table_id();
    let capacity = app.world().storages().tables[table].capacity();
    assert_eq!(
        table_of(&app, row),
        format!(
            "   #{}, table {} holds 2 of {capacity}",
            stored.armored.index(),
            table.as_usize()
        )
    );
    let row = row_of(&app, list, stored.stunned);
    assert_eq!(label_of(&app, row).text, "Health, Stunned (sparse)");
    assert!(table_of(&app, row).contains(" holds 4 of "));
}

#[test]
fn each_sort_orders_the_rows() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);

    filter_mut(&mut app, list).sort = ArchetypeSort::Components;
    app.update();
    assert_eq!(
        listed_of(&app, list, &stored.all()),
        [stored.armored, stored.stunned, stored.health]
    );

    filter_mut(&mut app, list).sort = ArchetypeSort::Id;
    app.update();
    let mut by_id = stored.all();
    by_id.sort();
    assert_eq!(listed_of(&app, list, &stored.all()), by_id);
    let all = shown(&app, list);
    assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
}

#[test]
fn the_filter_matches_component_names_and_archetype_ids() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);

    set_query(&mut app, list, "armor");
    assert_eq!(listed_of(&app, list, &stored.all()), [stored.armored]);
    let row = row_of(&app, list, stored.armored);
    assert_eq!(label_of(&app, row).matched, [0, 1, 2, 3, 4]);

    set_query(&mut app, list, "stun");
    assert_eq!(listed_of(&app, list, &stored.all()), [stored.stunned]);

    set_query(&mut app, list, &format!("#{}", stored.health.index()));
    assert_eq!(shown(&app, list), [stored.health]);
    assert!(label_of(&app, row_of(&app, list, stored.health))
        .matched
        .is_empty());

    set_query(&mut app, list, &stored.armored.index().to_string());
    assert!(shown(&app, list).contains(&stored.armored));

    set_query(&mut app, list, "");
    assert_eq!(listed_of(&app, list, &stored.all()).len(), 3);
    assert!(label_of(&app, row_of(&app, list, stored.armored))
        .matched
        .is_empty());
}

#[test]
fn hide_empty_leaves_out_empty_archetypes_and_those_holding_only_the_inspectors_ui() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let gone = app.world_mut().spawn(Armor).id();
    let empty = archetype_of(&app, gone);
    app.world_mut().despawn(gone);
    let panel = app.world_mut().spawn(InspectorUi).id();
    let widget = app.world_mut().spawn((Widget, ChildOf(panel))).id();
    let inspector_only = archetype_of(&app, widget);
    let mixed_ui = app.world_mut().spawn((Health, ChildOf(panel))).id();
    let app_parent = app.world_mut().spawn_empty().id();
    app.world_mut().spawn((Health, ChildOf(app_parent)));
    let mixed = archetype_of(&app, mixed_ui);
    sync(&mut app);
    sync(&mut app);

    let hidden = counts(&app, list);
    assert!(!shown(&app, list).contains(&empty));
    assert!(!shown(&app, list).contains(&inspector_only));
    let row = row_of(&app, list, mixed);
    assert_eq!(text_of::<ArchetypeRowCount>(&app, row), "1");

    filter_mut(&mut app, list).hide_empty = false;
    app.update();
    let all = counts(&app, list);
    assert!(shown(&app, list).contains(&empty));
    assert!(shown(&app, list).contains(&inspector_only));
    assert_eq!(all.empty, 0);
    assert_eq!(
        all.listed + all.internal,
        hidden.listed + hidden.empty + hidden.internal
    );
    let row = row_of(&app, list, inspector_only);
    assert_eq!(text_of::<ArchetypeRowCount>(&app, row), "0");
    assert!(hidden
        .to_string()
        .contains(&format!("{} empty hidden", hidden.empty)));
}

#[test]
fn hide_internal_leaves_out_resource_observer_and_registered_system_archetypes() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    app.init_resource::<Ledger>();
    let observer = app
        .world_mut()
        .add_observer(|_: On<TreeItemActivate>| {})
        .id();
    let system = app.world_mut().register_system(|| {}).entity();
    let ledger = app.world().resource_entity::<Ledger>().unwrap();
    let stored = spawn_stored(&mut app);
    app.world_mut().flush();
    let internal = [
        archetype_of(&app, ledger),
        archetype_of(&app, observer),
        archetype_of(&app, system),
    ];
    sync(&mut app);

    let hidden = counts(&app, list);
    assert!(listed_of(&app, list, &internal).is_empty());
    assert_eq!(listed_of(&app, list, &stored.all()).len(), 3);
    assert!(hidden.internal >= 3);
    assert!(hidden
        .to_string()
        .contains(&format!(", {} internal hidden, ", hidden.internal)));

    filter_mut(&mut app, list).hide_internal = false;
    app.update();
    let all = counts(&app, list);
    assert_eq!(all.internal, 0);
    assert_eq!(listed_of(&app, list, &internal).len(), 3);
    assert!(!all.to_string().contains("internal"));
    assert_eq!(all.listed, hidden.listed + hidden.internal);
}

#[test]
fn a_word_found_whole_in_a_component_name_ranks_before_scattered_matches() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let world = app.world_mut();
    let scattered = world.spawn(MessageHub).id();
    for _ in 0..4 {
        world.spawn(MessageHub);
    }
    let whole = world.spawn(Meshy).id();
    let ours = [archetype_of(&app, scattered), archetype_of(&app, whole)];
    sync(&mut app);
    assert_eq!(listed_of(&app, list, &ours), ours);

    set_query(&mut app, list, "mesh");
    assert_eq!(listed_of(&app, list, &ours), [ours[1], ours[0]]);
    set_query(&mut app, list, "MESH");
    assert_eq!(listed_of(&app, list, &ours), [ours[1], ours[0]]);
    set_query(&mut app, list, "m h");
    assert_eq!(listed_of(&app, list, &ours), ours);
}

#[test]
fn the_count_line_has_the_totals_and_the_rows_beyond_the_cap() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    spawn_stored(&mut app);
    sync(&mut app);
    sync(&mut app);

    let all = counts(&app, list);
    assert_eq!(all.totals, archetype_totals(app.world()));
    assert_eq!(all.more, 0);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    assert_eq!(text_of::<ArchetypeListCount>(&app, body), all.to_string());

    app.world_mut()
        .get_mut::<InspectorArchetypeList>(list)
        .unwrap()
        .max_rows = 2;
    sync(&mut app);
    let capped = counts(&app, list);
    assert_eq!((capped.listed, capped.more), (2, all.listed - 2));
    assert_eq!(shown(&app, list).len(), 2);
    let totals = capped.totals;
    assert_eq!(
        text_of::<ArchetypeListCount>(&app, body),
        format!(
            "2 archetypes, {} more, {} internal hidden, {} empty hidden\nWorld: {} archetypes ({} empty), {} tables, {} entities",
            all.listed - 2,
            capped.internal,
            capped.empty,
            totals.archetypes,
            totals.empty,
            totals.tables,
            totals.entities
        )
    );

    set_query(&mut app, list, "armor");
    let filtered = counts(&app, list);
    assert_eq!(filtered.listed + filtered.filtered, all.listed);
    assert!(filtered.filtered > 0);
}

#[test]
fn rows_follow_entities_moving_between_archetypes_and_new_archetypes() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    let health_row = row_of(&app, list, stored.health);
    let armored_row = row_of(&app, list, stored.armored);

    app.world_mut()
        .entity_mut(stored.first_health)
        .insert(Armor);
    sync(&mut app);
    assert_eq!(row_of(&app, list, stored.health), health_row);
    assert_eq!(row_of(&app, list, stored.armored), armored_row);
    assert_eq!(text_of::<ArchetypeRowCount>(&app, health_row), "2");
    assert_eq!(text_of::<ArchetypeRowCount>(&app, armored_row), "3");
    assert!(table_of(&app, armored_row).contains(" holds 3 of "));
    assert_eq!(
        listed_of(&app, list, &stored.all()),
        [stored.armored, stored.health, stored.stunned]
    );

    let knight = app
        .world_mut()
        .spawn((Health, Armor, Name::new("Knight")))
        .id();
    let knight = archetype_of(&app, knight);
    assert!(!shown(&app, list).contains(&knight));
    sync(&mut app);
    assert!(shown(&app, list).contains(&knight));
    let row = row_of(&app, list, knight);
    assert_eq!(label_of(&app, row).text, "Armor, Health, Name");
}

#[test]
fn a_hidden_list_does_no_work_until_it_is_shown() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    spawn_stored(&mut app);
    sync(&mut app);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let refreshed = |app: &App| {
        app.world()
            .entity(list)
            .get_ref::<ListedArchetypes>()
            .unwrap()
            .last_changed()
    };
    let before = refreshed(&app);

    app.world_mut().entity_mut(body).insert(Visibility::Hidden);
    let late = app.world_mut().spawn((Armor, Stunned)).id();
    let late = archetype_of(&app, late);
    for _ in 0..3 {
        sync(&mut app);
    }
    filter_mut(&mut app, list).query = "stun".into();
    app.update();
    assert_eq!(refreshed(&app), before);
    assert!(!shown(&app, list).contains(&late));

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();
    assert_ne!(refreshed(&app), before);
    assert!(shown(&app, list).contains(&late));
}

#[derive(Resource, Default)]
struct Opened(Vec<String>);

fn record_opened(app: &mut App) {
    app.init_resource::<Opened>();
    app.add_observer(|open: On<OpenInspectorPanel>, mut opened: ResMut<Opened>| {
        opened.0.push(open.key.clone());
    });
}

fn activate(app: &mut App, list: Entity, row: Entity) {
    app.world_mut().trigger(TreeItemActivate {
        tree: list,
        item: row,
    });
    app.update();
}

#[test]
fn clicking_a_row_keeps_the_typed_filter_and_replaces_only_the_archetype_token() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    app.world_mut().resource_mut::<EntityTreeFilter>().0 = "player".into();
    app.update();

    let row = row_of(&app, list, stored.armored);
    activate(&mut app, list, row);
    assert_eq!(
        app.world().resource::<EntityTreeFilter>().0,
        format!("player archetype:{}", stored.armored.index())
    );
    let row = row_of(&app, list, stored.stunned);
    activate(&mut app, list, row);
    assert_eq!(
        app.world().resource::<EntityTreeFilter>().0,
        format!("player archetype:{}", stored.stunned.index())
    );
    let row = row_of(&app, list, stored.stunned);
    activate(&mut app, list, row);
    assert_eq!(app.world().resource::<EntityTreeFilter>().0, "player");
}

fn press(app: &mut App, row: Entity, key_code: KeyCode, logical_key: Key) {
    app.world_mut().trigger(FocusedInput::new(
        row,
        KeyboardInput {
            key_code,
            logical_key,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        },
        Entity::PLACEHOLDER,
    ));
    app.update();
}

#[test]
fn arrow_keys_move_the_focus_and_the_highlight_stays_on_the_narrowed_archetype() {
    let mut app = test_app();
    app.add_plugins(bevy_ui_widgets::TreePlugin)
        .init_resource::<InputFocus>()
        .init_resource::<InputFocusVisible>();
    let list = spawn_list(&mut app);
    app.world_mut().entity_mut(list).insert(TreeView::default());
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    app.update();
    let health = row_of(&app, list, stored.health);
    let armored = row_of(&app, list, stored.armored);
    activate(&mut app, list, health);
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(health)
    );

    press(&mut app, health, KeyCode::ArrowDown, Key::ArrowDown);
    assert_eq!(app.world().resource::<InputFocus>().get(), Some(armored));
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(health)
    );
    assert_eq!(
        app.world().resource::<EntityTreeFilter>().0,
        format!("archetype:{}", stored.health.index())
    );

    press(&mut app, armored, KeyCode::Enter, Key::Enter);
    assert_eq!(
        app.world().resource::<EntityTreeFilter>().0,
        format!("archetype:{}", stored.armored.index())
    );
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(armored)
    );
}

#[test]
fn clicking_a_row_narrows_the_entity_tree_and_clicking_it_again_clears_it() {
    let mut app = test_app();
    record_opened(&mut app);
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    let row = row_of(&app, list, stored.armored);

    activate(&mut app, list, row);
    assert_eq!(
        app.world().resource::<EntityTreeFilter>().0,
        format!("archetype:{}", stored.armored.index())
    );
    assert_eq!(
        app.world().resource::<Opened>().0,
        [InspectorPanels::ENTITIES]
    );
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(row)
    );

    activate(&mut app, list, row);
    assert_eq!(app.world().resource::<EntityTreeFilter>().0, "");
    assert_eq!(app.world().get::<SelectedTreeItem>(list).unwrap().0, None);
    assert_eq!(app.world().resource::<Opened>().0.len(), 1);

    app.world_mut().resource_mut::<EntityTreeFilter>().0 =
        format!("archetype:{}", stored.stunned.index());
    app.update();
    assert_eq!(
        app.world().get::<SelectedTreeItem>(list).unwrap().0,
        Some(row_of(&app, list, stored.stunned))
    );
    app.world_mut().resource_mut::<EntityTreeFilter>().0.clear();
    app.update();
    assert_eq!(app.world().get::<SelectedTreeItem>(list).unwrap().0, None);
}

/// The local entities the entity tree shows rows for, sorted.
fn tree_entities(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut entities: Vec<Entity> = world
        .query::<&InspectorEntityRow>()
        .iter(world)
        .filter(|row| row.source == InspectorSource::Local)
        .map(|row| row.inspected)
        .collect();
    entities.sort();
    entities
}

fn single<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> Entity {
    let world = app.world_mut();
    world.query_filtered::<Entity, F>().single(world).unwrap()
}

#[test]
fn clicking_a_row_shows_the_archetypes_entities_in_the_entities_panel() {
    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorArchetypesPlugin);
    crate::overlay::tests::press(&mut app);
    let stored = spawn_stored(&mut app);
    let armored: Vec<Entity> = {
        let world = app.world_mut();
        let mut armored: Vec<Entity> = world
            .query_filtered::<Entity, With<Armor>>()
            .iter(world)
            .collect();
        armored.sort();
        armored
    };
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::ARCHETYPES));
    app.update();
    sync(&mut app);
    let list = single::<With<InspectorArchetypeList>>(&mut app);
    let row = row_of(&app, list, stored.armored);

    activate(&mut app, list, row);
    app.update();
    assert!(shown_in_world(app.world(), list));
    let tree = single::<With<crate::entity_tree::InspectorTreeView>>(&mut app);
    assert!(shown_in_world(app.world(), tree));
    assert_eq!(tree_entities(&mut app), armored);

    activate(&mut app, list, row);
    app.update();
    let all = tree_entities(&mut app);
    assert!(all.contains(&stored.first_health));
    assert!(all.len() > armored.len());
}

#[test]
fn rows_have_a_tooltip_with_paths_storage_and_the_table() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    let panel = app.world_mut().spawn(InspectorUi).id();
    app.world_mut().spawn((Health, Stunned, ChildOf(panel)));
    let app_parent = app.world_mut().spawn_empty().id();
    let child = app
        .world_mut()
        .spawn((Health, Stunned, ChildOf(app_parent)))
        .id();
    sync(&mut app);

    let child_archetype = archetype_of(&app, child);
    let row = row_of(&app, list, child_archetype);
    assert_eq!(text_of::<ArchetypeRowCount>(&app, row), "1");
    let header = descendant_with::<FeathersTreeItemHeader>(app.world(), row).unwrap();
    let tooltip = app.world().get::<Tooltip>(header).unwrap().text.clone();
    let lines: Vec<&str> = tooltip.lines().collect();
    assert_eq!(
        lines[0],
        format!(
            "Archetype {}: 2 entities, 1 of them the inspector's UI",
            child_archetype.index()
        )
    );
    assert!(lines[1].starts_with("Table "));
    assert!(lines[1].contains(": 2 entities of every archetype stored in it, capacity "));
    assert!(lines[1].ends_with(", 2 columns"));
    assert!(lines[2].ends_with("ChildOf (table)"));
    assert!(lines[3].ends_with("archetype_list::tests::Health (table)"));
    assert!(lines[4].ends_with("archetype_list::tests::Stunned (sparse set)"));

    let row = row_of(&app, list, stored.stunned);
    let header = descendant_with::<FeathersTreeItemHeader>(app.world(), row).unwrap();
    let tooltip = app.world().get::<Tooltip>(header).unwrap().text.clone();
    assert!(tooltip.starts_with(&format!(
        "Archetype {}: 1 entities\nTable ",
        stored.stunned.index()
    )));
}

#[test]
fn show_entities_narrows_the_tree_and_copy_puts_the_names_on_the_clipboard() {
    let mut app = test_app();
    record_opened(&mut app);
    app.init_resource::<Clipboard>();
    let stored = spawn_stored(&mut app);
    let world = app.world_mut();

    let args = actions::archetype_args(stored.stunned);
    let result = world
        .run_editor_action_with::<ShowArchetypeEntities>(args.clone())
        .unwrap();
    assert_eq!(result, ActionResult::Finished);
    assert_eq!(
        world.resource::<EntityTreeFilter>().0,
        format!("archetype:{}", stored.stunned.index())
    );
    assert_eq!(world.resource::<Opened>().0, [InspectorPanels::ENTITIES]);

    let result = world
        .run_editor_action_with::<CopyArchetypeComponents>(args)
        .unwrap();
    assert_eq!(result, ActionResult::Finished);
    let ClipboardRead::Ready(Ok(text)) = world.resource_mut::<Clipboard>().fetch_text() else {
        panic!("the clipboard holds no text");
    };
    assert_eq!(text, "Health, Stunned");

    let missing = ActionArgs::new().with("archetype", i64::MAX);
    assert_eq!(
        world
            .editor_action_unavailable_reason(ShowArchetypeEntities::ID, missing)
            .unwrap(),
        Some("No archetype with this id".into())
    );
    world.remove_resource::<Clipboard>();
    assert_eq!(
        world
            .editor_action_unavailable_reason(
                CopyArchetypeComponents::ID,
                actions::archetype_args(stored.health)
            )
            .unwrap(),
        Some("No clipboard".into())
    );
}

#[test]
fn the_row_menu_shows_entities_and_copies_component_names() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    let row = row_of(&app, list, stored.health);
    let header = descendant_with::<FeathersTreeItemHeader>(app.world(), row).unwrap();
    let menu = app.world().get::<ActionContextMenu>(header).unwrap();
    assert_eq!(menu.context, ARCHETYPE_CONTEXT);
    assert_eq!(
        menu.args.get_i64("archetype"),
        Some(stored.health.index() as i64)
    );
    let entries = app
        .world()
        .resource::<ActionContextMenus>()
        .entries(ARCHETYPE_CONTEXT);
    assert_eq!(
        entries,
        [
            ActionMenuEntry::action::<ShowArchetypeEntities>(),
            ActionMenuEntry::action::<CopyArchetypeComponents>()
        ]
    );
}

#[test]
fn show_in_archetypes_lists_the_selected_entitys_archetype() {
    let mut app = test_app();
    record_opened(&mut app);
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    let world = app.world_mut();
    assert_eq!(
        world
            .editor_action_unavailable_reason(ShowArchetype::ID, ActionArgs::new())
            .unwrap(),
        Some("No entity is selected".into())
    );
    world.resource_mut::<InspectorSelection>().0 = Some(InspectableEntity::new(
        stored.first_health,
        InspectorSource::Local,
    ));
    let result = world.run_editor_action::<ShowArchetype>().unwrap();
    assert_eq!(result, ActionResult::Finished);
    assert_eq!(world.resource::<Opened>().0, [InspectorPanels::ARCHETYPES]);
    app.update();
    assert_eq!(
        app.world().get::<ArchetypeListFilter>(list).unwrap().query,
        format!("#{}", stored.health.index())
    );
    assert_eq!(shown(&app, list), [stored.health]);
}

#[test]
fn show_in_archetypes_turns_off_hide_internal_for_an_internal_archetype() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let observer = app
        .world_mut()
        .add_observer(|_: On<TreeItemActivate>| {})
        .id();
    app.world_mut().flush();
    sync(&mut app);
    let archetype = archetype_of(&app, observer);
    assert!(!shown(&app, list).contains(&archetype));

    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(observer, InspectorSource::Local));
    app.world_mut()
        .run_editor_action::<ShowArchetype>()
        .unwrap();
    app.update();
    let filter = app.world().get::<ArchetypeListFilter>(list).unwrap();
    assert!(!filter.hide_internal);
    assert!(filter.hide_empty);
    assert_eq!(shown(&app, list), [archetype]);
}

#[test]
fn show_in_archetypes_turns_off_hide_empty_for_an_archetype_of_the_inspectors_ui() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let panel = app.world_mut().spawn(InspectorUi).id();
    let widget = app.world_mut().spawn((Widget, ChildOf(panel))).id();
    sync(&mut app);
    let archetype = archetype_of(&app, widget);
    assert!(!shown(&app, list).contains(&archetype));

    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(widget, InspectorSource::Local));
    app.world_mut()
        .run_editor_action::<ShowArchetype>()
        .unwrap();
    app.update();
    let filter = app.world().get::<ArchetypeListFilter>(list).unwrap();
    assert!(!filter.hide_empty);
    assert!(filter.hide_internal);
    assert_eq!(shown(&app, list), [archetype]);
}

#[test]
fn the_cap_keeps_the_first_rows_of_each_sort() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    app.world_mut()
        .get_mut::<InspectorArchetypeList>(list)
        .unwrap()
        .max_rows = 2;
    sync(&mut app);
    assert_eq!(shown(&app, list), [stored.health, stored.armored]);

    filter_mut(&mut app, list).sort = ArchetypeSort::Components;
    app.update();
    assert_eq!(shown(&app, list), [stored.armored, stored.stunned]);

    filter_mut(&mut app, list).sort = ArchetypeSort::Id;
    app.update();
    let mut by_id = stored.all();
    by_id.sort();
    assert_eq!(shown(&app, list), by_id[..2]);
}

#[test]
fn without_the_plugin_show_in_archetypes_says_the_panel_is_not_added() {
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
        .get(InspectorPanels::ARCHETYPES)
        .is_none());
    let entity = app.world_mut().spawn(Health).id();
    let world = app.world_mut();
    world.resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(entity, InspectorSource::Local));
    assert!(!world.is_editor_action_available(ShowArchetype::ID).unwrap());
    assert_eq!(
        world
            .editor_action_unavailable_reason(ShowArchetype::ID, ActionArgs::new())
            .unwrap(),
        Some(NO_ARCHETYPE_PANEL.into())
    );
    assert_eq!(
        world
            .resource::<ActionContextMenus>()
            .entries(ARCHETYPE_FIELD_CONTEXT),
        [ActionMenuEntry::action::<ShowArchetype>()]
    );
}

#[test]
fn the_plugin_registers_the_panel_at_the_bottom_without_an_icon() {
    let app = test_app();
    let panels = app.world().resource::<InspectorPanels>();
    let panel = panels.get(InspectorPanels::ARCHETYPES).unwrap();
    assert_eq!(panel.title(), "Archetypes");
    assert_eq!(
        panel.placement(),
        &InspectorPanelPlacement::edge(DockEdge::Bottom)
    );
    assert!(panel.icon().is_none());
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note_and_no_rows() {
    let mut app = test_app();
    let list = spawn_list(&mut app);
    spawn_stored(&mut app);
    sync(&mut app);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let note = descendant_with::<ArchetypeListNote>(app.world(), body).unwrap();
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
    assert_eq!(app.world().get::<Text>(note).unwrap().0, LOCAL_ONLY_NOTE);
}

/// Opens the archetype list in the current presentation of `app` and returns it after a refresh,
/// checking that its rows and count line are built.
pub(crate) fn opened_list(app: &mut App) -> Entity {
    let stored = spawn_stored(app);
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::ARCHETYPES));
    app.update();
    sync(app);
    let list = single::<With<InspectorArchetypeList>>(app);
    assert!(shown(app, list).contains(&stored.armored));
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    assert_eq!(
        text_of::<ArchetypeListCount>(app, body),
        counts(app, list).to_string()
    );
    list
}

#[test]
fn the_filter_box_and_the_list_filter_follow_each_other() {
    let mut app = test_app();
    app.add_plugins(bevy_text::TextPlugin);
    let list = spawn_list(&mut app);
    let body = app.world().get::<ChildOf>(list).unwrap().parent();
    let input = app
        .world_mut()
        .spawn((
            ArchetypeListFilterInput,
            EditableText::default(),
            ChildOf(body),
        ))
        .observe(archetype_filter_changed)
        .id();
    app.update();

    set_query(&mut app, list, "armor");
    assert_eq!(
        app.world().get::<EditableText>(input).unwrap().value(),
        "armor"
    );
    set_query(&mut app, list, "");
    assert_eq!(app.world().get::<EditableText>(input).unwrap().value(), "");

    app.world_mut()
        .get_mut::<EditableText>(input)
        .unwrap()
        .queue_edit(TextEdit::Insert("stun".into()));
    app.update();
    assert_eq!(
        app.world().get::<ArchetypeListFilter>(list).unwrap().query,
        "stun"
    );
}

#[test]
fn the_panel_shows_in_the_overlay_and_its_controls_follow_the_filter() {
    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorArchetypesPlugin);
    crate::overlay::tests::press(&mut app);
    let list = opened_list(&mut app);
    let toggle = single::<With<ArchetypeListEmptyToggle>>(&mut app);
    let internal = single::<With<ArchetypeListInternalToggle>>(&mut app);
    assert!(app.world().entity(internal).contains::<Checked>());
    assert!(descendant_with::<ArchetypeListFilterInput>(
        app.world(),
        app.world().get::<ChildOf>(list).unwrap().parent()
    )
    .is_some());
    let select = single::<With<ArchetypeListSortSelect>>(&mut app);
    assert!(app.world().entity(toggle).contains::<Checked>());

    app.world_mut().trigger(ValueChange {
        source: toggle,
        value: false,
        is_final: true,
    });
    app.update();
    assert!(
        !app.world()
            .get::<ArchetypeListFilter>(list)
            .unwrap()
            .hide_empty
    );
    assert!(!app.world().entity(toggle).contains::<Checked>());
    assert!(app.world().entity(internal).contains::<Checked>());

    app.world_mut().trigger(ValueChange {
        source: internal,
        value: false,
        is_final: true,
    });
    app.update();
    assert!(
        !app.world()
            .get::<ArchetypeListFilter>(list)
            .unwrap()
            .hide_internal
    );
    assert!(!app.world().entity(internal).contains::<Checked>());

    let world = app.world_mut();
    let options: Vec<(Entity, usize)> = world
        .query::<(Entity, &OptionIndex)>()
        .iter(world)
        .map(|(option, index)| (option, index.0))
        .collect();
    let under_select = |mut entity: Entity| {
        while let Some(child_of) = world.get::<ChildOf>(entity) {
            entity = child_of.parent();
            if entity == select {
                return true;
            }
        }
        false
    };
    let id_option = options
        .into_iter()
        .find(|(option, index)| *index == 2 && under_select(*option))
        .map(|(option, _)| option)
        .unwrap();
    world.trigger(ValueChange {
        source: select,
        value: id_option,
        is_final: true,
    });
    app.update();
    assert_eq!(
        app.world().get::<ArchetypeListFilter>(list).unwrap().sort,
        ArchetypeSort::Id
    );
}

fn details_app() -> (App, Entity, Stored) {
    let mut app = test_app();
    app.add_plugins(bevy_ui_widgets::ButtonPlugin)
        .init_resource::<InputFocus>()
        .insert_resource(bevy_feathers::theme::UiTheme(
            bevy_feathers::dark_theme::create_dark_theme(),
        ));
    let mut units = bevy_feathers::controls::UnitsRegistry::default();
    units.insert(&bevy_feathers::controls::Dimensionless);
    app.insert_resource(units);
    app.world_mut()
        .resource_mut::<crate::details_panel::DetailsCollapsed>()
        .toggled
        .insert(crate::details_panel::ComponentKey::from("#entity"));
    let list = spawn_list(&mut app);
    let stored = spawn_stored(&mut app);
    sync(&mut app);
    app.world_mut()
        .spawn((InspectorUi, crate::details_panel::InspectorDetailsBody));
    app.world_mut().resource_mut::<InspectorSelection>().0 = Some(InspectableEntity::new(
        stored.first_health,
        InspectorSource::Local,
    ));
    app.update();
    (app, list, stored)
}

fn archetype_link(app: &App) -> Entity {
    app.world()
        .resource::<crate::details_panel::DetailsIndex>()
        .widget("#entity", "archetype")
        .unwrap()
}

#[test]
fn clicking_the_archetype_link_in_the_details_panel_lists_that_archetype() {
    let (mut app, list, stored) = details_app();
    record_opened(&mut app);
    let link = archetype_link(&app);
    app.world_mut()
        .trigger(bevy_ui_widgets::Activate { entity: link });
    app.update();
    assert_eq!(
        app.world().resource::<Opened>().0,
        [InspectorPanels::ARCHETYPES]
    );
    let filter = app.world().get::<ArchetypeListFilter>(list).unwrap();
    assert_eq!(filter.query, format!("#{}", stored.health.index()));
    assert!(filter.hide_empty && filter.hide_internal);
    assert_eq!(shown(&app, list), [stored.health]);
}

#[test]
fn enter_on_the_focused_archetype_link_lists_that_archetype() {
    let (mut app, list, stored) = details_app();
    record_opened(&mut app);
    let link = archetype_link(&app);
    press(&mut app, link, KeyCode::Enter, Key::Enter);
    app.update();
    assert_eq!(
        app.world().resource::<Opened>().0,
        [InspectorPanels::ARCHETYPES]
    );
    assert_eq!(
        app.world().get::<ArchetypeListFilter>(list).unwrap().query,
        format!("#{}", stored.health.index())
    );
}
