use super::*;
use crate::{
    actions::{MovePanel, OpenPanel, ResetLayout, SetPresentation},
    details_panel::InspectorDetailsBody,
    entity_tree::InspectorTreeView,
    overlay::tests::{
        click, close_panel, is_open, open_panel, press, row_count, send_key, shows, single,
        test_app, DETAILS, ENTITIES, RESOURCES,
    },
    presentation::CurrentPresentation,
    resource_list::InspectorResourceList,
    InspectorPanelAppExt, InspectorPanelPlacement,
};
use bevy_camera::{ComputedCameraValues, NormalizedRenderTarget, RenderTarget, RenderTargetInfo};
use bevy_ecs::query::Without;
use bevy_ecs::{query::QueryFilter, world::World};
use bevy_editor_actions::{ActionResult, EditorAction, EditorActionsWorldExt};
use bevy_input::keyboard::{Key, KeyCode};
use bevy_math::UVec2;
use bevy_picking::{
    backend::HitData,
    events::{Pointer, PointerDrag, PointerDragEnd, PointerDragStart, PointerPress},
    pointer::{Location, PointerButton, PointerId},
};
use bevy_ui::{widget::Text, InteractionDisabled, IsDefaultUiCamera};
use bevy_ui_widgets::{ContextMenuRequest, DialogEdge, DialogPlugin, DialogResizeHandle};
use bevy_window::{PrimaryWindow, Window, WindowRef, WindowResolution};

pub(crate) const VIEW: Vec2 = Vec2::new(1280.0, 720.0);

/// Adds what the floating presentation needs to a test app: the dialog widget, a primary window
/// and a default UI camera of [`VIEW`] size.
pub(crate) fn add_floating(app: &mut App) {
    if !app.is_plugin_added::<DialogPlugin>() {
        app.add_plugins(DialogPlugin);
    }
    add_floating_presentation(app);
    app.init_resource::<UiScale>()
        .init_resource::<bevy_picking::hover::PointerCaptureMap>();
    let world = app.world_mut();
    world.spawn((
        Window {
            resolution: WindowResolution::new(VIEW.x as u32, VIEW.y as u32),
            ..Default::default()
        },
        PrimaryWindow,
    ));
    world.spawn((
        camera(VIEW),
        RenderTarget::Window(WindowRef::Primary),
        IsDefaultUiCamera,
    ));
}

fn camera(size: Vec2) -> Camera {
    Camera {
        computed: ComputedCameraValues {
            target_info: Some(RenderTargetInfo {
                physical_size: UVec2::new(size.x as u32, size.y as u32),
                scale_factor: 1.0,
            }),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn floating_app() -> App {
    let mut app = test_app();
    add_floating(&mut app);
    app.insert_resource(CurrentPresentation::new(InspectorPresentations::FLOATING));
    app
}

fn shown_app() -> App {
    let mut app = floating_app();
    press(&mut app);
    app.update();
    app
}

/// The keys and rectangles of the boxes, in the order they are stacked, bottom to top.
pub(crate) fn boxes(app: &mut App) -> Vec<(String, Rect)> {
    let world = app.world_mut();
    let mut boxes: Vec<(Entity, String, Rect)> = world
        .query::<(Entity, &FloatingPanelBox, &Node, &UiTransform)>()
        .iter(world)
        .map(|(entity, panel_box, node, transform)| {
            (
                entity,
                panel_box.key().to_string(),
                box_rect(node, transform).unwrap(),
            )
        })
        .collect();
    let stack: Vec<Entity> = world.resource::<DialogStack>().iter().collect();
    boxes.sort_by_key(|(entity, ..)| stack.iter().position(|stacked| stacked == entity));
    boxes
        .into_iter()
        .map(|(_, key, rect)| (key, rect))
        .collect()
}

pub(crate) fn keys(app: &mut App) -> Vec<String> {
    boxes(app).into_iter().map(|(key, _)| key).collect()
}

pub(crate) fn rect_of(app: &mut App, key: &str) -> Rect {
    boxes(app)
        .into_iter()
        .find(|(existing, _)| existing == key)
        .unwrap()
        .1
}

fn box_entity(app: &mut App, key: &str) -> Entity {
    let world = app.world_mut();
    world
        .query::<(Entity, &FloatingPanelBox)>()
        .iter(world)
        .find(|(_, panel_box)| panel_box.key() == key)
        .unwrap()
        .0
}

/// The descendant of the box of `key` that matches `F`.
fn in_box<F: QueryFilter>(app: &mut App, key: &str) -> Entity {
    let root = box_entity(app, key);
    let world = app.world_mut();
    let matching: Vec<Entity> = world.query_filtered::<Entity, F>().iter(world).collect();
    descendants(app.world(), root)
        .into_iter()
        .find(|entity| matching.contains(entity))
        .unwrap()
}

fn descendants(world: &World, root: Entity) -> Vec<Entity> {
    let mut found = Vec::new();
    let mut stack = alloc::vec![root];
    while let Some(entity) = stack.pop() {
        found.push(entity);
        stack.extend(world.get::<Children>(entity).into_iter().flatten());
    }
    found
}

fn texts_in(world: &World, root: Entity) -> Vec<String> {
    descendants(world, root)
        .into_iter()
        .filter_map(|entity| world.get::<Text>(entity).map(|text| text.0.clone()))
        .collect()
}

fn pointer(position: Vec2) -> Pointer {
    Pointer::new(
        PointerId::Mouse,
        Location {
            target: NormalizedRenderTarget::None {
                width: VIEW.x as u32,
                height: VIEW.y as u32,
            },
            position,
        },
    )
}

fn hit(app: &mut App) -> HitData {
    let window = single::<With<PrimaryWindow>>(app);
    HitData::new(window, 0.0, None, None)
}

/// Drags the title bar of the box of `key` by `distance`, as the picking backend reports it.
pub(crate) fn drag_title(app: &mut App, key: &str, distance: Vec2) {
    let title = in_box::<With<DialogDragHandle>>(app, key);
    let from = rect_of(app, key).min + Vec2::new(40.0, 10.0);
    let hit = hit(app);
    let world = app.world_mut();
    world.trigger(PointerDragStart {
        entity: title,
        pointer: pointer(from),
        button: PointerButton::Primary,
        hit,
    });
    world.trigger(PointerDrag {
        entity: title,
        pointer: pointer(from + distance),
        button: PointerButton::Primary,
        distance,
        delta: distance,
    });
    world.trigger(PointerDragEnd {
        entity: title,
        pointer: pointer(from + distance),
        button: PointerButton::Primary,
        distance,
    });
    app.update();
}

/// Presses the body of the box of `key`, which brings it to the front.
pub(crate) fn bring_to_front(app: &mut App, key: &str) {
    let body = in_box::<With<FloatingPanelBody>>(app, key);
    press_on(app, body);
}

fn press_on(app: &mut App, target: Entity) {
    let hit = hit(app);
    app.world_mut().trigger(PointerPress {
        entity: target,
        pointer: pointer(Vec2::ZERO),
        button: PointerButton::Primary,
        hit,
        count: 1,
    });
    app.update();
    app.update();
}

fn set_presentation(app: &mut App, key: &str) {
    app.world_mut()
        .run_editor_action_by_id_with(SetPresentation::ID, SetPresentation::args(key))
        .unwrap();
    app.update();
    app.update();
}

fn default_rect_of(edge: DockEdge, index: usize, count: usize) -> Rect {
    placement_rect(edge, index, count, VIEW)
}

fn moved(rect: Rect, by: Vec2) -> Rect {
    Rect::from_corners(rect.min + by, rect.max + by)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    !a.intersect(b).is_empty()
}

fn inside(rect: Rect, view: Vec2) -> bool {
    rect.min.cmpge(Vec2::ZERO).all() && rect.max.cmple(view).all()
}

#[test]
fn each_open_panel_has_a_box_with_its_title_and_body() {
    let mut app = shown_app();
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES, DETAILS]);
    for (key, title) in [
        (ENTITIES, "Entities"),
        (RESOURCES, "Resources"),
        (DETAILS, "Details"),
    ] {
        let entity = box_entity(&mut app, key);
        assert!(texts_in(app.world(), entity).contains(&title.to_string()));
    }
    in_box::<With<InspectorTreeView>>(&mut app, ENTITIES);
    in_box::<With<InspectorResourceList>>(&mut app, RESOURCES);
    in_box::<With<InspectorDetailsBody>>(&mut app, DETAILS);
    let root = single::<With<InspectorFloating>>(&mut app);
    assert_eq!(app.world().get::<Pickable>(root), Some(&Pickable::IGNORE));
    assert!(shows(&mut app, ENTITIES));
    assert!(shows(&mut app, RESOURCES));
    assert!(shows(&mut app, DETAILS));
}

#[test]
fn the_observer_list_shows_in_its_own_box() {
    let mut app = floating_app();
    app.add_plugins(crate::InspectorObserversPlugin);
    press(&mut app);
    app.update();
    let list = crate::observer_list::tests::opened_list(&mut app);
    assert_eq!(
        in_box::<With<crate::observer_list::InspectorObserverList>>(
            &mut app,
            InspectorPanels::OBSERVERS
        ),
        list
    );
}

#[test]
fn the_archetype_list_shows_in_its_own_box() {
    let mut app = floating_app();
    app.add_plugins(crate::InspectorArchetypesPlugin);
    press(&mut app);
    app.update();
    let list = crate::archetype_list::tests::opened_list(&mut app);
    assert_eq!(
        in_box::<With<crate::archetype_list::InspectorArchetypeList>>(
            &mut app,
            InspectorPanels::ARCHETYPES
        ),
        list
    );
}

#[test]
fn the_schedule_list_shows_in_its_own_box() {
    let mut app = floating_app();
    app.add_plugins(crate::InspectorSchedulesPlugin);
    press(&mut app);
    app.update();
    let list = crate::schedule_list::tests::opened_list(&mut app);
    assert_eq!(
        in_box::<With<crate::schedule_list::InspectorScheduleList>>(
            &mut app,
            InspectorPanels::SCHEDULES
        ),
        list
    );
}

#[test]
fn the_diagnostic_list_shows_in_its_own_box() {
    let mut app = floating_app();
    app.add_plugins(crate::InspectorDiagnosticsPlugin);
    press(&mut app);
    app.update();
    let list = crate::diagnostic_list::tests::opened_list(&mut app);
    assert_eq!(
        in_box::<With<crate::diagnostic_list::InspectorDiagnosticList>>(
            &mut app,
            InspectorPanels::DIAGNOSTICS
        ),
        list
    );
}

#[test]
fn the_query_list_shows_in_its_own_box() {
    let mut app = floating_app();
    app.add_plugins(crate::InspectorQueryPlugin);
    press(&mut app);
    app.update();
    let list = crate::query_list::tests::opened_list(&mut app);
    assert_eq!(
        in_box::<With<crate::query_list::InspectorQueryList>>(&mut app, InspectorPanels::QUERY),
        list
    );
}

#[test]
fn the_boxes_start_at_their_placement_without_overlapping() {
    let mut app = shown_app();
    let entities = rect_of(&mut app, ENTITIES);
    let resources = rect_of(&mut app, RESOURCES);
    let details = rect_of(&mut app, DETAILS);
    assert_eq!(entities, default_rect_of(DockEdge::Left, 0, 2));
    assert_eq!(resources, default_rect_of(DockEdge::Left, 1, 2));
    assert_eq!(details, default_rect_of(DockEdge::Right, 0, 1));
    assert_eq!(entities.min.x, MARGIN);
    assert_eq!(entities.min.x, resources.min.x);
    assert!(entities.max.y < resources.min.y);
    assert!((details.max.x - (VIEW.x - MARGIN)).abs() < 0.01);
    for (a, b) in [
        (entities, resources),
        (entities, details),
        (resources, details),
    ] {
        assert!(!overlaps(a, b), "{a:?} overlaps {b:?}");
    }
    for rect in [entities, resources, details] {
        assert!(inside(rect, VIEW), "{rect:?}");
    }
}

#[test]
fn two_left_panels_cascade_when_the_window_is_too_short_to_share_it() {
    let short = Vec2::new(800.0, 200.0);
    let first = placement_rect(DockEdge::Left, 0, 2, short);
    let second = placement_rect(DockEdge::Left, 1, 2, short);
    assert_eq!(first.size(), second.size());
    assert_eq!(first.height(), FLOATING_MIN_SIZE.y);
    assert_eq!(second.min.x - first.min.x, CASCADE);
    assert!(second.min.y - first.min.y >= TITLE_HEIGHT);
    assert!(second.max.y <= short.y - MARGIN);
}

#[test]
fn bottom_panels_share_the_bottom_edge_between_the_sides() {
    let first = default_rect_of(DockEdge::Bottom, 0, 2);
    let second = default_rect_of(DockEdge::Bottom, 1, 2);
    let left = default_rect_of(DockEdge::Left, 0, 1);
    let right = default_rect_of(DockEdge::Right, 0, 1);
    assert!((first.max.y - (VIEW.y - MARGIN)).abs() < 0.01);
    assert_eq!(first.min.y, second.min.y);
    assert!(first.max.x < second.min.x);
    for rect in [first, second] {
        assert!(!overlaps(rect, left) && !overlaps(rect, right), "{rect:?}");
    }
}

#[test]
fn the_close_button_and_the_close_action_despawn_the_box() {
    let mut app = shown_app();
    let close = in_box::<With<FloatingPanelClose>>(&mut app, RESOURCES);
    click(&mut app, close);
    app.update();
    assert!(!is_open(&mut app, RESOURCES));
    assert_eq!(keys(&mut app), [ENTITIES, DETAILS]);

    app.world_mut()
        .run_editor_action_by_id_with(ClosePanel::ID, ClosePanel::args(DETAILS))
        .unwrap();
    app.update();
    assert_eq!(keys(&mut app), [ENTITIES]);
}

#[test]
fn opening_a_panel_spawns_its_box_at_the_default_for_its_placement() {
    let mut app = floating_app();
    close_panel(&mut app, DETAILS);
    press(&mut app);
    app.update();
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES]);
    open_panel(&mut app, DETAILS);
    app.update();
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES, DETAILS]);
    assert_eq!(
        rect_of(&mut app, DETAILS),
        default_rect_of(DockEdge::Right, 0, 1)
    );
}

#[test]
fn a_press_on_a_box_brings_it_to_the_front() {
    let mut app = shown_app();
    let body = in_box::<With<FloatingPanelBody>>(&mut app, ENTITIES);
    press_on(&mut app, body);
    assert_eq!(keys(&mut app), [RESOURCES, DETAILS, ENTITIES]);
    let layout: Vec<String> = app
        .world()
        .resource::<FloatingLayout>()
        .iter()
        .map(|(key, _)| key.to_string())
        .collect();
    assert_eq!(layout, [RESOURCES, DETAILS, ENTITIES]);
    let z = |app: &mut App, key: &str| {
        let entity = box_entity(app, key);
        app.world().get::<GlobalZIndex>(entity).unwrap().0
    };
    assert!(z(&mut app, ENTITIES) > z(&mut app, DETAILS));

    open_panel(&mut app, RESOURCES);
    app.update();
    assert_eq!(keys(&mut app), [DETAILS, ENTITIES, RESOURCES]);
}

#[test]
fn dragging_the_title_bar_moves_the_box_and_the_layout_follows() {
    let mut app = shown_app();
    let before = rect_of(&mut app, DETAILS);
    drag_title(&mut app, DETAILS, Vec2::new(-200.0, 40.0));
    let after = rect_of(&mut app, DETAILS);
    assert_eq!(after, moved(before, Vec2::new(-200.0, 40.0)));
    assert_eq!(
        app.world().resource::<FloatingLayout>().rect(DETAILS),
        Some(after)
    );
}

#[test]
fn rectangles_and_order_survive_hiding_and_switching_presentations() {
    let mut app = shown_app();
    drag_title(&mut app, ENTITIES, Vec2::new(300.0, 20.0));
    let set = Rect::new(500.0, 100.0, 800.0, 400.0);
    app.world_mut()
        .resource_mut::<FloatingLayout>()
        .set_rect(DETAILS, set);
    app.update();
    let body = in_box::<With<FloatingPanelBody>>(&mut app, RESOURCES);
    press_on(&mut app, body);
    let before = boxes(&mut app);
    assert_eq!(rect_of(&mut app, DETAILS), set);
    assert_eq!(keys(&mut app), [ENTITIES, DETAILS, RESOURCES]);

    press(&mut app);
    press(&mut app);
    app.update();
    assert_eq!(boxes(&mut app), before);

    set_presentation(&mut app, InspectorPresentations::OVERLAY);
    assert!(boxes(&mut app).is_empty());
    set_presentation(&mut app, InspectorPresentations::FLOATING);
    assert_eq!(boxes(&mut app), before);
}

#[test]
fn the_entity_tree_in_a_box_has_rows_on_the_frame_it_opens() {
    let mut app = floating_app();
    let subject = app.world_mut().spawn(Name::new("Subject")).id();
    app.update();
    press(&mut app);
    assert_eq!(row_count(&mut app, subject), 1);
}

#[test]
fn reset_layout_restores_the_default_boxes_and_reopens_closed_panels() {
    let mut app = shown_app();
    let defaults = boxes(&mut app);
    drag_title(&mut app, ENTITIES, Vec2::new(300.0, 20.0));
    close_panel(&mut app, DETAILS);
    app.update();
    bring_to_front(&mut app, ENTITIES);
    assert_eq!(keys(&mut app), [RESOURCES, ENTITIES]);
    assert_ne!(rect_of(&mut app, ENTITIES), defaults[0].1);

    let result = app.world_mut().run_editor_action::<ResetLayout>();
    assert_eq!(result.unwrap(), ActionResult::Finished);
    app.update();
    app.update();
    assert!(is_open(&mut app, DETAILS));
    assert_eq!(boxes(&mut app), defaults);
    let saved: Vec<String> = app
        .world()
        .resource::<FloatingLayout>()
        .iter()
        .map(|(key, _)| key.to_string())
        .collect();
    assert_eq!(saved, [ENTITIES, RESOURCES, DETAILS]);
}

/// Drags `target` from `from` through each of `steps`, distances from `from`, running a frame
/// after every pointer event as the picking backend reports a drag.
fn drag_in_steps(
    app: &mut App,
    target: Entity,
    from: Vec2,
    steps: &[Vec2],
    each: impl Fn(&mut App, Vec2),
) {
    let hit = hit(app);
    app.world_mut().trigger(PointerDragStart {
        entity: target,
        pointer: pointer(from),
        button: PointerButton::Primary,
        hit,
    });
    app.update();
    let mut last = Vec2::ZERO;
    for &distance in steps {
        app.world_mut().trigger(PointerDrag {
            entity: target,
            pointer: pointer(from + distance),
            button: PointerButton::Primary,
            distance,
            delta: distance - last,
        });
        last = distance;
        app.update();
        each(app, distance);
    }
    app.world_mut().trigger(PointerDragEnd {
        entity: target,
        pointer: pointer(from + last),
        button: PointerButton::Primary,
        distance: last,
    });
    app.update();
}

#[test]
fn a_box_follows_every_step_of_a_drag_and_a_resize() {
    let mut app = shown_app();
    let start = rect_of(&mut app, DETAILS);
    let steps = [
        Vec2::new(-10.0, 4.0),
        Vec2::new(-25.0, 9.0),
        Vec2::new(-60.0, 15.0),
        Vec2::new(-61.0, 15.0),
        Vec2::new(-140.0, 40.0),
    ];
    let title = in_box::<With<DialogDragHandle>>(&mut app, DETAILS);
    drag_in_steps(
        &mut app,
        title,
        start.min + Vec2::new(40.0, 10.0),
        &steps,
        |app, distance| {
            let expected = moved(start, distance);
            assert_eq!(rect_of(app, DETAILS), expected);
            assert_eq!(
                app.world().resource::<FloatingLayout>().rect(DETAILS),
                Some(expected)
            );
        },
    );
    app.update();
    let moved_to = moved(start, steps[4]);
    assert_eq!(rect_of(&mut app, DETAILS), moved_to);

    let handle = {
        let world = app.world_mut();
        let details = box_entity_in(world, DETAILS);
        world
            .query::<(Entity, &DialogResizeHandle, &ChildOf)>()
            .iter(world)
            .find(|(_, handle, parent)| parent.parent() == details && handle.0 == DialogEdge::Left)
            .unwrap()
            .0
    };
    let from = Vec2::new(moved_to.min.x, moved_to.center().y);
    let widths = [
        Vec2::new(-5.0, 0.0),
        Vec2::new(-30.0, 0.0),
        Vec2::new(-31.0, 0.0),
        Vec2::new(-80.0, 0.0),
    ];
    drag_in_steps(&mut app, handle, from, &widths, |app, distance| {
        let expected = Rect::new(
            moved_to.min.x + distance.x,
            moved_to.min.y,
            moved_to.max.x,
            moved_to.max.y,
        );
        assert_eq!(rect_of(app, DETAILS), expected);
    });
    app.update();
    assert_eq!(
        rect_of(&mut app, DETAILS),
        Rect::new(
            moved_to.min.x - 80.0,
            moved_to.min.y,
            moved_to.max.x,
            moved_to.max.y
        )
    );
}

fn box_entity_in(world: &mut World, key: &str) -> Entity {
    world
        .query::<(Entity, &FloatingPanelBox)>()
        .iter(world)
        .find(|(_, panel_box)| panel_box.key() == key)
        .unwrap()
        .0
}

#[test]
fn a_rectangle_smaller_than_a_box_can_be_is_grown_to_the_smallest_size() {
    let mut app = shown_app();
    app.world_mut()
        .resource_mut::<FloatingLayout>()
        .set_rect(DETAILS, Rect::new(300.0, 200.0, 301.0, 201.0));
    app.update();
    let rect = rect_of(&mut app, DETAILS);
    assert_eq!(rect.min, Vec2::new(300.0, 200.0));
    assert_eq!(rect.size(), FLOATING_MIN_SIZE);
    assert_eq!(
        app.world().resource::<FloatingLayout>().rect(DETAILS),
        Some(rect)
    );
}

#[test]
fn moving_a_panel_and_opening_it_in_a_group_are_unavailable() {
    let mut app = shown_app();
    let body = in_box::<With<FloatingPanelBody>>(&mut app, ENTITIES);
    let world = app.world_mut();
    for edge in [DockEdge::Left, DockEdge::Right, DockEdge::Bottom] {
        let args = MovePanel::args(ENTITIES, edge);
        assert!(!world
            .is_editor_action_available_with(MovePanel::ID, args)
            .unwrap());
    }
    let in_group = OpenPanel::args_in_group(DETAILS, body);
    assert!(!world
        .is_editor_action_available_with(OpenPanel::ID, in_group)
        .unwrap());
    assert!(world
        .is_editor_action_available_with(OpenPanel::ID, OpenPanel::args(DETAILS))
        .unwrap());
}

#[test]
fn the_title_bar_context_menu_closes_its_panel() {
    let mut app = shown_app();
    let title = in_box::<With<DialogDragHandle>>(&mut app, DETAILS);
    app.world_mut().trigger(ContextMenuRequest {
        entity: title,
        position: Vec2::new(1300.0, 20.0),
        camera: None,
    });
    app.update();
    let wanted = RunAction::new::<ClosePanel>()
        .with_args(ClosePanel::args(DETAILS))
        .with_label("Close");
    let world = app.world_mut();
    let close = world
        .query_filtered::<(Entity, &RunAction), Without<FloatingPanelClose>>()
        .iter(world)
        .find(|(_, run)| **run == wanted)
        .map(|(entity, _)| entity);
    let close = close.expect("the context menu has a Close entry for the panel");
    assert!(world.get::<InteractionDisabled>(close).is_none());
    click(&mut app, close);
    app.update();
    assert!(!is_open(&mut app, DETAILS));
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES]);
}

#[test]
fn an_app_rectangle_on_the_registration_is_where_the_box_starts() {
    let mut app = floating_app();
    let rect = Rect::new(400.0, 200.0, 700.0, 500.0);
    app.register_inspector_panel(
        "app.custom",
        InspectorPanel::new(
            "Custom",
            InspectorPanelPlacement::edge(DockEdge::Left),
            || bsn! { Node },
        )
        .with_floating_rect(rect),
    );
    press(&mut app);
    app.update();
    assert_eq!(rect_of(&mut app, "app.custom"), rect);
    assert_eq!(
        rect_of(&mut app, ENTITIES),
        default_rect_of(DockEdge::Left, 0, 2)
    );
}

#[test]
fn escape_leaves_the_boxes_open() {
    let mut app = shown_app();
    send_key(&mut app, &[], KeyCode::Escape, Key::Escape);
    app.update();
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES, DETAILS]);
}

#[test]
fn boxes_move_back_into_a_smaller_window() {
    let mut app = shown_app();
    let small = Vec2::new(900.0, 500.0);
    let camera_entity = single::<With<IsDefaultUiCamera>>(&mut app);
    *app.world_mut().get_mut::<Camera>(camera_entity).unwrap() = camera(small);
    app.update();
    app.update();
    for (key, rect) in boxes(&mut app) {
        assert!(inside(rect, small), "{key}: {rect:?}");
    }
}

#[test]
fn the_header_shows_only_in_a_wide_box() {
    let mut app = floating_app();
    app.register_inspector_panel(
        "app.headed",
        InspectorPanel::new(
            "Headed",
            InspectorPanelPlacement::edge(DockEdge::Bottom),
            || bsn! { Node },
        )
        .with_header(|| bsn! { Node }),
    );
    press(&mut app);
    app.update();
    let header = in_box::<With<FloatingPanelHeader>>(&mut app, "app.headed");
    let display = |app: &App| app.world().get::<Node>(header).unwrap().display;
    assert_eq!(display(&app), Display::Flex);
    app.world_mut()
        .resource_mut::<FloatingLayout>()
        .set_rect("app.headed", Rect::new(300.0, 300.0, 500.0, 450.0));
    app.update();
    app.update();
    assert_eq!(display(&app), Display::None);
}

#[test]
fn hiding_the_presentation_hides_its_boxes() {
    let mut app = shown_app();
    press(&mut app);
    assert!(!shows(&mut app, ENTITIES));
    let world = app.world_mut();
    assert_eq!(world.query::<&FloatingPanelBox>().iter(world).count(), 3);
}

#[test]
fn text_typed_into_a_box_reaches_its_input_and_escape_keeps_the_box() {
    use crate::entity_tree::EntityTreeFilterInput;
    use bevy_input_focus::{FocusCause, InputDispatchPlugin, InputFocus};
    use bevy_text::EditableText;

    let mut app = floating_app();
    app.add_plugins((
        bevy_input::InputPlugin,
        bevy_text::TextPlugin,
        bevy_ui_widgets::TextInputPlugin,
        InputDispatchPlugin,
    ))
    .add_message::<bevy_window::Ime>()
    .add_message::<bevy_picking::events::PointerRelease>()
    .init_resource::<bevy_picking::events::PointerState>();
    press(&mut app);
    app.update();
    let input = in_box::<With<EntityTreeFilterInput>>(&mut app, ENTITIES);
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(input, FocusCause::Navigated);
    for character in ["c", "u"] {
        crate::overlay::tests::write_key(
            &mut app,
            &[],
            KeyCode::KeyA,
            Key::Character(character.into()),
        );
        app.update();
        crate::overlay::tests::release_keys(&mut app);
    }
    app.update();
    let text = app
        .world()
        .get::<EditableText>(input)
        .unwrap()
        .value()
        .into_owned();
    assert_eq!(text, "cu");
    send_key(&mut app, &[], KeyCode::Escape, Key::Escape);
    app.update();
    assert_eq!(keys(&mut app), [ENTITIES, RESOURCES, DETAILS]);
}
