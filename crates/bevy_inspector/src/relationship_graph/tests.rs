use super::*;
use crate::{
    actions::{ENTITY_CONTEXT, RELATIONSHIPS_CONTEXT},
    entity_tree::InspectorUi,
    InspectorPanelPlacement, OpenInspectorPanel,
};
use alloc::vec;
use bevy_app::{App, TaskPoolPlugin};
use bevy_asset::{AssetApp, AssetPlugin};
use bevy_camera::{visibility::Visibility, NormalizedRenderTarget};
use bevy_ecs::{component::ComponentInfo, name::Name, resource::Resource, system::ResMut};
use bevy_editor_actions::{
    ActionContextMenus, ActionMenuEntry, ActionResult, EditorAction, EditorActionsWorldExt,
};
use bevy_math::Vec2;
use bevy_picking::{
    backend::HitData,
    events::Pointer,
    pointer::{Location, PointerId},
};
use bevy_ui_widgets::DockEdge;

use super::actions::ShowInRelationshipsGraph;

#[derive(Component)]
#[relationship(relationship_target = TargetedBy)]
struct Targets(Entity);

#[derive(Component)]
#[relationship_target(relationship = Targets)]
struct TargetedBy(Vec<Entity>);

fn test_app() -> App {
    let mut app = App::new();
    app.add_plugins((
        TaskPoolPlugin::default(),
        bevy_time::TimePlugin,
        AssetPlugin::default(),
        bevy_scene::ScenePlugin,
        InspectorRelationshipGraphPlugin,
    ));
    app.init_asset::<bevy_image::Image>();
    app.init_asset::<bevy_text::Font>();
    app.world_mut().register_component::<bevy_window::Window>();
    app.init_resource::<bevy_picking::hover::PointerCaptureMap>();
    app.init_resource::<bevy_ui::UiScale>();
    app
}

/// Spawns the panel body and returns its canvas.
fn spawn_panel(app: &mut App) -> Entity {
    let world = app.world_mut();
    let body = world
        .spawn_scene(relationship_graph_body())
        .unwrap()
        .insert(InspectorUi)
        .id();
    descendant_with::<InspectorRelationshipGraph>(world, body).unwrap()
}

/// A shelf with two children, one with a child of its own, under a room, and a guard that
/// targets the shelf.
struct Scene {
    room: Entity,
    shelf: Entity,
    book: Entity,
    candle: Entity,
    bookmark: Entity,
    guard: Entity,
}

fn spawn_scene(app: &mut App) -> Scene {
    let world = app.world_mut();
    let room = world.spawn(Name::new("Room")).id();
    let shelf = world.spawn((Name::new("Shelf"), ChildOf(room))).id();
    let book = world.spawn((Name::new("Book"), ChildOf(shelf))).id();
    let candle = world.spawn((Name::new("Candle"), ChildOf(shelf))).id();
    let bookmark = world.spawn((Name::new("Bookmark"), ChildOf(book))).id();
    let guard = world.spawn((Name::new("Guard"), Targets(shelf))).id();
    Scene {
        room,
        shelf,
        book,
        candle,
        bookmark,
        guard,
    }
}

fn select(app: &mut App, entity: Entity) {
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(entity, InspectorSource::Local));
    app.update();
}

fn sync(app: &mut App) {
    app.world_mut()
        .resource_mut::<RelationshipGraphSync>()
        .set_dirty();
    app.update();
}

fn state(app: &App, canvas: Entity) -> &ShownGraph {
    app.world().get::<ShownGraph>(canvas).unwrap()
}

fn card_of(app: &App, canvas: Entity, entity: Entity) -> Option<Entity> {
    state(app, canvas)
        .cards
        .get(&RelationshipCard::Entity(entity))
        .copied()
}

fn shown_entities(app: &App, canvas: Entity) -> Vec<Entity> {
    let mut shown: Vec<Entity> = state(app, canvas)
        .cards
        .keys()
        .filter_map(|card| match card {
            RelationshipCard::Entity(entity) => Some(*entity),
            RelationshipCard::More { .. } => None,
        })
        .collect();
    shown.sort();
    shown
}

fn sorted(mut entities: Vec<Entity>) -> Vec<Entity> {
    entities.sort();
    entities
}

fn title(app: &App, card: Entity) -> String {
    let world = app.world();
    let title = world.get::<Children>(card).unwrap()[0];
    world.get::<Text>(title).unwrap().0.clone()
}

fn status(app: &App, canvas: Entity) -> String {
    let world = app.world();
    let body = world.get::<ChildOf>(canvas).unwrap().parent();
    let line = descendant_with::<RelationshipGraphStatus>(world, body).unwrap();
    world.get::<Text>(line).unwrap().0.clone()
}

fn edge_keys(app: &App, canvas: Entity) -> Vec<(ComponentId, Entity, Entity)> {
    let mut keys: Vec<(ComponentId, Entity, Entity)> = state(app, canvas)
        .edges
        .keys()
        .filter_map(|edge| match (edge.from, edge.to) {
            (RelationshipCard::Entity(from), RelationshipCard::Entity(to)) => {
                Some((edge.kind, from, to))
            }
            _ => None,
        })
        .collect();
    keys.sort();
    keys
}

fn pointer_event_parts(entity: Entity) -> (Pointer, HitData) {
    let location = Location {
        target: NormalizedRenderTarget::None {
            width: 1,
            height: 1,
        },
        position: Vec2::ZERO,
    };
    (
        Pointer::new(PointerId::Mouse, location),
        HitData::new(entity, 0.0, None, None),
    )
}

fn click(app: &mut App, entity: Entity, drag: Option<Vec2>) {
    let (pointer, hit) = pointer_event_parts(entity);
    let world = app.world_mut();
    world.trigger(PointerPress {
        entity,
        pointer: pointer.clone(),
        button: PointerButton::Primary,
        hit: hit.clone(),
        count: 1,
    });
    if let Some(distance) = drag {
        world.trigger(PointerDrag {
            entity,
            pointer: pointer.clone(),
            button: PointerButton::Primary,
            distance,
            delta: distance,
        });
    }
    world.trigger(PointerClick {
        entity,
        pointer,
        button: PointerButton::Primary,
        hit,
        duration: core::time::Duration::from_millis(10),
        count: 1,
    });
    if drag.is_some() {
        world.trigger(PointerDragEnd {
            entity,
            pointer: pointer_event_parts(entity).0,
            button: PointerButton::Primary,
            distance: drag.unwrap_or_default(),
        });
    }
    app.update();
}

#[test]
fn no_selection_shows_the_hint_and_no_cards() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    spawn_scene(&mut app);
    sync(&mut app);
    assert!(state(&app, canvas).cards.is_empty());
    assert_eq!(status(&app, canvas), NO_SELECTION_HINT);
    assert_eq!(state(&app, canvas).gathers, 0);
}

#[test]
fn a_selected_parent_shows_its_relationships_out_to_two_steps() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);

    assert_eq!(
        shown_entities(&app, canvas),
        sorted(vec![s.room, s.shelf, s.book, s.candle, s.bookmark, s.guard])
    );
    let world = app.world();
    let child_of = world.component_id::<ChildOf>().unwrap();
    let targets = world.component_id::<Targets>().unwrap();
    let mut expected = vec![
        (child_of, s.shelf, s.room),
        (child_of, s.book, s.shelf),
        (child_of, s.candle, s.shelf),
        (child_of, s.bookmark, s.book),
        (targets, s.guard, s.shelf),
    ];
    expected.sort();
    assert_eq!(edge_keys(&app, canvas), expected);

    let shelf = card_of(&app, canvas, s.shelf).unwrap();
    assert_eq!(title(&app, shelf), "Shelf");
    let caption = descendant_with::<RelationshipCardCaption>(app.world(), shelf).unwrap();
    assert_eq!(
        app.world().get::<Text>(caption).unwrap().0,
        s.shelf.to_string()
    );
    assert_eq!(
        app.world().get::<GraphSelected>(canvas).map(|s| s.node),
        Some(shelf)
    );
    assert_eq!(status(&app, canvas), "5 related entities within 2 steps");

    let filters = &state(&app, canvas).filters;
    assert_eq!(
        filters.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
        [child_of, targets]
    );
    assert!(filters
        .iter()
        .all(|(_, toggle)| app.world().get::<Checked>(*toggle).is_some()));
    let tones: Vec<u8> = state(&app, canvas)
        .edges
        .iter()
        .filter(|(key, _)| key.kind == targets)
        .map(|(_, edge)| app.world().get::<GraphEdgeTone>(*edge).unwrap().0)
        .collect();
    assert_eq!(tones, [1]);
    assert!(state(&app, canvas)
        .edges
        .values()
        .all(|edge| app.world().get::<Text>(*edge).is_none()));
}

#[test]
fn an_idle_refresh_gathers_again_and_writes_nothing() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    sync(&mut app);
    let redraws = state(&app, canvas).redraws;
    let gathers = state(&app, canvas).gathers;
    let body = app.world().get::<ChildOf>(canvas).unwrap().parent();
    let before = app.world_mut().change_tick();
    for _ in 0..3 {
        sync(&mut app);
    }
    let now = app.world_mut().change_tick();
    assert_eq!(state(&app, canvas).redraws, redraws);
    assert_eq!(state(&app, canvas).gathers, gathers + 3);

    let world = app.world();
    let mut stack = vec![body];
    while let Some(entity) = stack.pop() {
        let entity = world.entity(entity);
        if let Some(children) = entity.get::<Children>() {
            stack.extend(children.iter());
        }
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
fn a_refresh_keeps_cards_and_follows_new_relationships_and_renames() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    let book = card_of(&app, canvas, s.book).unwrap();
    let edges = state(&app, canvas).edges.clone();

    let lamp = app
        .world_mut()
        .spawn((Name::new("Lamp"), ChildOf(s.shelf)))
        .id();
    app.world_mut()
        .entity_mut(s.book)
        .insert(Name::new("Atlas"));
    sync(&mut app);
    assert_eq!(card_of(&app, canvas, s.book), Some(book));
    assert_eq!(title(&app, book), "Atlas");
    assert!(card_of(&app, canvas, lamp).is_some());
    for (key, edge) in edges {
        assert_eq!(state(&app, canvas).edges.get(&key), Some(&edge));
    }

    app.world_mut().despawn(s.guard);
    sync(&mut app);
    assert!(card_of(&app, canvas, s.guard).is_none());
    assert_eq!(state(&app, canvas).filters.len(), 1);
}

#[test]
fn depth_and_kind_filters_change_the_graph_at_once() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    let targets = app.world().component_id::<Targets>().unwrap();

    app.world_mut()
        .get_mut::<InspectorRelationshipGraph>(canvas)
        .unwrap()
        .options
        .depth = 1;
    app.update();
    assert_eq!(
        shown_entities(&app, canvas),
        sorted(vec![s.room, s.shelf, s.book, s.candle, s.guard])
    );
    assert_eq!(
        status(&app, canvas),
        "4 related entities within 1 step, 1 relationship leads further out"
    );

    let toggle = state(&app, canvas)
        .filters
        .iter()
        .find(|(kind, _)| *kind == targets)
        .unwrap()
        .1;
    app.world_mut().trigger(ValueChange {
        source: toggle,
        value: false,
        is_final: true,
    });
    app.update();
    assert!(card_of(&app, canvas, s.guard).is_none());
    assert!(app.world().get::<Checked>(toggle).is_none());
    assert_eq!(state(&app, canvas).filters.len(), 2);
}

#[test]
fn related_entities_past_the_cap_show_as_one_more_card() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let world = app.world_mut();
    let crate_entity = world.spawn(Name::new("Crate")).id();
    for index in 0..30 {
        world.spawn((Name::new(format!("Apple {index}")), ChildOf(crate_entity)));
    }
    let child_of = world.component_id::<ChildOf>().unwrap();
    select(&mut app, crate_entity);

    let more = RelationshipCard::More {
        entity: crate_entity,
        kind: child_of,
        side: RelationshipSide::Target,
    };
    let card = *state(&app, canvas).cards.get(&more).unwrap();
    assert_eq!(title(&app, card), "+18 more");
    assert!(state(&app, canvas)
        .edges
        .contains_key(&RelationshipGraphEdge {
            kind: child_of,
            from: more,
            to: RelationshipCard::Entity(crate_entity),
        }));
    assert_eq!(
        status(&app, canvas),
        "At least 30 related entities within 2 steps, 12 shown and 18 left out by the cap"
    );

    click(&mut app, card, None);
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(crate_entity, InspectorSource::Local))
    );
}

#[test]
fn clicking_a_card_selects_its_entity_and_centers_the_graph_on_it() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    let guard = card_of(&app, canvas, s.guard).unwrap();

    click(&mut app, guard, Some(Vec2::new(20.0, 0.0)));
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(s.shelf, InspectorSource::Local)),
        "a drag selects nothing"
    );
    assert_eq!(app.world().resource::<DraggedCard>().0, None);

    app.world_mut().entity_mut(guard).insert(GraphLayoutPinned);
    click(&mut app, guard, Some(Vec2::new(1.0, 0.0)));
    assert_eq!(
        app.world().resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(s.guard, InspectorSource::Local))
    );
    app.update();
    assert_eq!(card_of(&app, canvas, s.guard), Some(guard));
    assert_eq!(
        app.world().get::<GraphSelected>(canvas).map(|s| s.node),
        Some(guard)
    );
    assert!(app.world().get::<GraphLayoutPinned>(guard).is_none());
    assert_eq!(
        shown_entities(&app, canvas),
        sorted(vec![s.guard, s.shelf, s.room, s.book, s.candle])
    );
}

#[test]
fn entities_without_relationships_or_gone_say_so() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let lone = app.world_mut().spawn(Name::new("Lone")).id();
    select(&mut app, lone);
    assert_eq!(status(&app, canvas), NO_RELATIONSHIPS_NOTE);
    assert_eq!(shown_entities(&app, canvas), [lone]);

    app.world_mut().despawn(lone);
    sync(&mut app);
    assert_eq!(status(&app, canvas), GONE_NOTE);
    assert!(state(&app, canvas).cards.is_empty());
}

#[test]
fn a_hidden_panel_runs_nothing() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    let body = app.world().get::<ChildOf>(canvas).unwrap().parent();
    app.world_mut().entity_mut(body).insert(Visibility::Hidden);
    select(&mut app, s.shelf);
    sync(&mut app);
    assert!(app.world().get::<ShownGraph>(canvas).is_none());

    app.world_mut()
        .entity_mut(body)
        .insert(Visibility::Inherited);
    app.update();
    assert_eq!(shown_entities(&app, canvas).len(), 6);
}

#[cfg(feature = "remote")]
#[test]
fn a_remote_source_shows_the_local_only_note() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    assert!(!state(&app, canvas).cards.is_empty());

    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    sync(&mut app);
    assert!(state(&app, canvas).cards.is_empty());
    assert_eq!(status(&app, canvas), LOCAL_ONLY_NOTE);
}

#[test]
fn show_in_relationships_graph_selects_the_entity_and_opens_the_panel() {
    #[derive(Resource, Default)]
    struct Opened(Vec<String>);
    let mut app = test_app();
    app.init_resource::<Opened>();
    app.add_observer(|open: On<OpenInspectorPanel>, mut opened: ResMut<Opened>| {
        opened.0.push(open.key.clone());
    });
    let s = spawn_scene(&mut app);
    let menus = app.world().resource::<ActionContextMenus>();
    for context in [ENTITY_CONTEXT, RELATIONSHIPS_CONTEXT] {
        assert!(menus.entries(context).iter().any(|entry| matches!(
            entry,
            ActionMenuEntry::Action { id, .. } if id == ShowInRelationshipsGraph::ID
        )));
    }

    let world = app.world_mut();
    assert_eq!(
        world
            .editor_action_unavailable_reason(ShowInRelationshipsGraph::ID, ActionArgs::new())
            .unwrap(),
        Some("No entity is selected".into())
    );
    assert_eq!(
        world
            .run_editor_action_with::<ShowInRelationshipsGraph>(ShowInRelationshipsGraph::args(
                s.guard
            ))
            .unwrap(),
        ActionResult::Finished
    );
    assert_eq!(
        world.resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(s.guard, InspectorSource::Local))
    );
    assert_eq!(
        world.resource::<Opened>().0,
        [InspectorPanels::RELATIONSHIPS]
    );
}

#[test]
fn the_panel_joins_the_bottom_edge_and_draws_in_the_overlay() {
    let panel = InspectorPanel::relationships();
    assert_eq!(panel.title(), "Relationships");
    assert_eq!(
        *panel.placement(),
        InspectorPanelPlacement::edge(DockEdge::Bottom)
    );

    let mut app = crate::overlay::tests::test_app();
    app.add_plugins(InspectorRelationshipGraphPlugin);
    crate::overlay::tests::press(&mut app);
    let s = spawn_scene(&mut app);
    app.world_mut()
        .trigger(OpenInspectorPanel::new(InspectorPanels::RELATIONSHIPS));
    app.update();
    select(&mut app, s.shelf);
    sync(&mut app);
    let world = app.world_mut();
    let canvas = world
        .query_filtered::<Entity, With<InspectorRelationshipGraph>>()
        .single(world)
        .unwrap();
    assert_eq!(shown_entities(&app, canvas).len(), 6);
}

#[test]
fn the_center_stays_selected_whatever_the_canvas_selects() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    let shelf = card_of(&app, canvas, s.shelf).unwrap();
    let guard = card_of(&app, canvas, s.guard).unwrap();
    let selected = |app: &App| app.world().get::<GraphSelected>(canvas).map(|s| s.node);

    let world = app.world_mut();
    world
        .entity_mut(canvas)
        .insert(GraphSelected { node: guard });
    world.flush();
    assert_eq!(selected(&app), Some(shelf));

    let world = app.world_mut();
    world.entity_mut(canvas).remove::<GraphSelected>();
    world.flush();
    assert_eq!(selected(&app), Some(shelf));
}

#[test]
fn more_cards_are_quiet_and_cannot_be_selected() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let world = app.world_mut();
    let parent = world.spawn(Name::new("Crate")).id();
    for _ in 0..20 {
        world.spawn(ChildOf(parent));
    }
    select(&mut app, parent);
    let card = state(&app, canvas)
        .cards
        .iter()
        .find(|(key, _)| matches!(key, RelationshipCard::More { .. }))
        .map(|(_, card)| *card)
        .unwrap();
    let world = app.world();
    assert!(world.get::<GraphNodeUnselectable>(card).is_some());
    let title = world.get::<Children>(card).unwrap()[0];
    assert_eq!(
        world
            .get::<ThemeTextColor>(title)
            .map(|color| color.0.clone()),
        Some(tokens::TEXT_DIM)
    );
    assert_eq!(
        world
            .get::<TextFont>(title)
            .map(|font| font.font_size.clone()),
        Some(size::SMALL_FONT)
    );
}

#[test]
fn a_redraw_orders_the_cards_as_a_fresh_one_would() {
    fn card_order(app: &App, canvas: Entity) -> Vec<RelationshipCard> {
        let world = app.world();
        world
            .get::<Children>(canvas)
            .unwrap()
            .iter()
            .filter_map(|child| world.get::<RelationshipCard>(*child).copied())
            .collect()
    }
    let mut clicked = test_app();
    let canvas = spawn_panel(&mut clicked);
    let s = spawn_scene(&mut clicked);
    select(&mut clicked, s.shelf);
    let guard = card_of(&clicked, canvas, s.guard).unwrap();
    click(&mut clicked, guard, None);
    clicked.update();

    let mut fresh = test_app();
    let fresh_canvas = spawn_panel(&mut fresh);
    let fresh_scene = spawn_scene(&mut fresh);
    select(&mut fresh, fresh_scene.guard);
    assert_eq!(card_order(&clicked, canvas).len(), 5);
    assert_eq!(
        card_order(&clicked, canvas)
            .iter()
            .map(|card| match card {
                RelationshipCard::Entity(entity) => entity.index_u32(),
                RelationshipCard::More { .. } => u32::MAX,
            })
            .collect::<Vec<_>>(),
        card_order(&fresh, fresh_canvas)
            .iter()
            .map(|card| match card {
                RelationshipCard::Entity(entity) => entity.index_u32(),
                RelationshipCard::More { .. } => u32::MAX,
            })
            .collect::<Vec<_>>()
    );
}

#[test]
fn more_than_eight_kinds_share_tones_and_label_the_shared_ones() {
    macro_rules! kinds {
        ($($source:ident $target:ident),*) => {
            $(
                #[derive(Component)]
                #[relationship(relationship_target = $target)]
                struct $source(Entity);

                #[derive(Component)]
                #[relationship_target(relationship = $source)]
                struct $target(Vec<Entity>);
            )*
        };
    }
    kinds!(K1 T1, K2 T2, K3 T3, K4 T4, K5 T5, K6 T6, K7 T7, K8 T8, K9 T9);

    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let world = app.world_mut();
    let hub = world.spawn(Name::new("Hub")).id();
    world.spawn(K1(hub));
    world.spawn(K2(hub));
    world.spawn(K3(hub));
    world.spawn(K4(hub));
    world.spawn(K5(hub));
    world.spawn(K6(hub));
    world.spawn(K7(hub));
    world.spawn(K8(hub));
    world.spawn(K9(hub));
    select(&mut app, hub);

    let world = app.world();
    assert_eq!(state(&app, canvas).filters.len(), 9);
    let mut labeled: Vec<(String, u8)> = state(&app, canvas)
        .edges
        .values()
        .filter_map(|edge| {
            let text = world.get::<Text>(*edge)?;
            Some((text.0.clone(), world.get::<GraphEdgeTone>(*edge)?.0))
        })
        .collect();
    labeled.sort();
    assert_eq!(labeled, [("K1".to_string(), 0), ("K9".to_string(), 8)]);
    assert_eq!(GraphEdgeTone(8).index(), GraphEdgeTone(0).index());
}

#[cfg(feature = "remote")]
#[test]
fn switching_to_a_remote_source_and_back_redraws_the_graph() {
    let mut app = test_app();
    let canvas = spawn_panel(&mut app);
    let s = spawn_scene(&mut app);
    select(&mut app, s.shelf);
    let local = app.world().resource::<InspectorSources>().clone();
    app.insert_resource(InspectorSources::remote_main("localhost", 1));
    app.update();
    assert!(state(&app, canvas).cards.is_empty());
    assert_eq!(status(&app, canvas), LOCAL_ONLY_NOTE);

    app.insert_resource(local);
    app.update();
    if app.world().resource::<InspectorSelection>().0.is_none() {
        assert_eq!(status(&app, canvas), NO_SELECTION_HINT);
        select(&mut app, s.shelf);
    }
    assert_eq!(shown_entities(&app, canvas).len(), 6);
    assert_eq!(status(&app, canvas), "5 related entities within 2 steps");
}

#[cfg(feature = "remote")]
#[test]
fn show_in_relationships_graph_acts_on_a_local_row_while_a_remote_entity_is_selected() {
    let mut app = test_app();
    let s = spawn_scene(&mut app);
    let remote = crate::remote::RemoteSource::new("localhost", 1, crate::WorldKind::Main);
    app.world_mut().resource_mut::<InspectorSelection>().0 = Some(InspectableEntity::new(
        s.guard,
        InspectorSource::Remote(remote),
    ));
    let world = app.world_mut();
    assert_eq!(
        world
            .editor_action_unavailable_reason(ShowInRelationshipsGraph::ID, ActionArgs::new())
            .unwrap(),
        Some(LOCAL_ONLY_NOTE.into())
    );
    assert_eq!(
        world
            .run_editor_action_with::<ShowInRelationshipsGraph>(ShowInRelationshipsGraph::args(
                s.shelf
            ))
            .unwrap(),
        ActionResult::Finished
    );
    assert_eq!(
        world.resource::<InspectorSelection>().0,
        Some(InspectableEntity::new(s.shelf, InspectorSource::Local))
    );
}

/// An app that lays the panel out with the graph canvas's own layout, in an 800 by 600 window.
fn layout_app() -> (App, Entity) {
    use bevy_camera::{Camera, ComputedCameraValues, RenderTarget, RenderTargetInfo};
    use bevy_math::UVec2;
    use bevy_ui::{UiPlugin, UiTargetCamera};
    use bevy_ui_widgets::graph::{GraphCanvasPlugin, GraphLayoutPlugin};
    use bevy_window::{PrimaryWindow, WindowResolution};

    const SIZE: UVec2 = UVec2::new(800, 600);
    let mut app = test_app();
    app.add_plugins((
        bevy_transform::TransformPlugin,
        bevy_text::TextPlugin,
        UiPlugin,
        GraphCanvasPlugin,
        GraphLayoutPlugin,
    ))
    .init_asset::<bevy_image::TextureAtlasLayout>()
    .init_resource::<bevy_picking::hover::HoverMap>()
    .init_resource::<bevy_picking::events::PointerState>()
    .add_message::<bevy_picking::pointer::PointerInput>()
    .add_message::<bevy_picking::backend::PointerHits>()
    .init_resource::<bevy_input::ButtonInput<bevy_input::keyboard::KeyCode>>();
    let world = app.world_mut();
    world.spawn((
        bevy_window::Window {
            resolution: WindowResolution::new(SIZE.x, SIZE.y),
            ..Default::default()
        },
        PrimaryWindow,
    ));
    let camera = world
        .spawn((
            Camera {
                computed: ComputedCameraValues {
                    target_info: Some(RenderTargetInfo {
                        physical_size: SIZE,
                        scale_factor: 1.0,
                    }),
                    ..Default::default()
                },
                ..Default::default()
            },
            RenderTarget::None { size: SIZE },
        ))
        .id();
    let canvas = spawn_panel(&mut app);
    let world = app.world_mut();
    let body = world.get::<ChildOf>(canvas).unwrap().parent();
    world.entity_mut(body).insert(UiTargetCamera(camera));
    let mut node = world.get_mut::<Node>(body).unwrap();
    node.width = px(SIZE.x as f32);
    node.height = px(SIZE.y as f32);
    (app, canvas)
}

fn positions(app: &App, canvas: Entity) -> Vec<(u32, Vec2)> {
    let world = app.world();
    let mut positions: Vec<(u32, Vec2)> = state(app, canvas)
        .cards
        .iter()
        .filter_map(|(key, card)| match key {
            RelationshipCard::Entity(entity) => Some((
                entity.index_u32(),
                world
                    .get::<bevy_ui_widgets::graph::GraphNode>(*card)?
                    .position(),
            )),
            RelationshipCard::More { .. } => None,
        })
        .collect();
    positions.sort_by_key(|(index, _)| *index);
    positions
}

#[test]
fn a_click_and_a_fresh_selection_lay_out_the_same() {
    let (mut clicked, canvas) = layout_app();
    let s = spawn_scene(&mut clicked);
    select(&mut clicked, s.shelf);
    for _ in 0..4 {
        clicked.update();
    }
    let book = card_of(&clicked, canvas, s.book).unwrap();
    click(&mut clicked, book, None);
    for _ in 0..4 {
        clicked.update();
    }

    let (mut fresh, fresh_canvas) = layout_app();
    let fresh_scene = spawn_scene(&mut fresh);
    select(&mut fresh, fresh_scene.book);
    for _ in 0..4 {
        fresh.update();
    }
    let laid_out = positions(&clicked, canvas);
    assert_eq!(laid_out.len(), 6);
    assert!(laid_out.iter().any(|(_, position)| *position != Vec2::ZERO));
    assert_eq!(laid_out, positions(&fresh, fresh_canvas));
}
