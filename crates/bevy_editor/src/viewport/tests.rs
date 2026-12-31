use alloc::{string::ToString, vec::Vec};
use core::time::Duration;

use bevy_app::{App, PreUpdate};
use bevy_asset::{AssetApp, AssetPlugin, Assets};
use bevy_camera::{
    primitives::Aabb, Camera, Camera2d, Camera3d, Projection, RenderTarget, RenderTargetInfo,
};
use bevy_ecs::{name::Name, prelude::*, query::QueryFilter, schedule::ScheduleLabel};
use bevy_feathers::controls::{ButtonVariant, FeathersButtonGroup};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoAxis, TransformGizmoCamera, TransformGizmoFocus, TransformGizmoMode,
    TransformGizmoSettings, TransformGizmoState,
};
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput, NativeKeyCode},
    mouse::{MouseButton, MouseButtonInput},
    ButtonInput, ButtonState,
};
use bevy_inspector::{
    operations::{SetInspectorMode, SetPresentation, ToggleInspector},
    overlay::{
        InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement, InspectorPresentation,
    },
    pane_header::CenterBodyNode,
    InspectableEntity, InspectorAlsoSelected, InspectorMode, InspectorSelection, InspectorSource,
};
use bevy_light::DirectionalLight;
use bevy_math::{UVec2, Vec2, Vec3};
use bevy_mesh::{Mesh, Mesh3d};
use bevy_operations::{keys::ActiveOperationContexts, run::OperationsWorldExt};
use bevy_picking::{
    backend::{HitData, PointerHits},
    pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    InteractionPlugin, PickingPlugin, PickingSystems,
};
use bevy_scene_document::open_scene;
use bevy_shape::Cuboid;
use bevy_transform::{
    components::{GlobalTransform, Transform},
    TransformPlugin,
};
use bevy_ui::{widget::ViewportNode, UiTargetCamera};
use bevy_ui_widgets::DockEdge;
use bevy_window::{PrimaryWindow, RequestRedraw, Window};

use super::{drag::HandlePivot, *};
use crate::{
    activate_document,
    rows::ScenePaneToolSlot,
    tests::{show_editor, single, test_app_of},
    EditorDocument, EditorScenePlugin, EditorShellAppExt, ScenePaneTool, ScenePaneToolSide,
    ScenePaneTools,
};

mod markers;
mod overlays;
pub(crate) mod selection;
mod snapping;
mod surfaces;

const SIZE: UVec2 = UVec2::new(400, 300);
pub(crate) const CENTER: Vec2 = Vec2::new(200.0, 150.0);
pub(crate) const MOVE: PointerAction = PointerAction::Move { delta: Vec2::ZERO };

fn size_cameras(mut cameras: Query<(&mut Camera, &Projection), With<EditorViewportCamera>>) {
    for (mut camera, projection) in &mut cameras {
        let mut projection = projection.clone();
        projection.update(SIZE.x as f32, SIZE.y as f32);
        camera.computed.clip_from_view = projection.get_clip_from_view();
        camera.computed.target_info = Some(RenderTargetInfo {
            physical_size: SIZE,
            scale_factor: 1.0,
        });
    }
}

fn hidden_app(setup: impl FnOnce(&mut App)) -> App {
    hidden_app_of(AssetPlugin::default(), setup)
}

fn hidden_app_of(assets: AssetPlugin, setup: impl FnOnce(&mut App)) -> App {
    let mut app = test_app_of(assets, |_| {});
    app.add_plugins((
        TransformPlugin,
        PickingPlugin,
        InteractionPlugin,
        EditorViewportPlugin,
    ))
    .init_asset::<Mesh>()
    .add_message::<RequestRedraw>()
    .init_schedule(AfterDrag)
    .add_systems(PreUpdate, size_cameras.before(PickingSystems::ProcessInput));
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    setup(&mut app);
    app.finish();
    app.cleanup();
    app
}

pub(crate) fn app_with(setup: impl FnOnce(&mut App)) -> App {
    app_of(AssetPlugin::default(), setup)
}

pub(crate) fn app_of(assets: AssetPlugin, setup: impl FnOnce(&mut App)) -> App {
    let mut app = hidden_app_of(assets, setup);
    show_editor(&mut app);
    app.update();
    app
}

fn viewport_app() -> App {
    app_with(|app| {
        app.world_mut()
            .spawn((Camera3d::default(), Transform::from_xyz(0.0, 0.0, 5.0)));
    })
}

fn count<F: QueryFilter>(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query_filtered::<(), F>().iter(world).count()
}

pub(crate) fn viewport_camera(app: &mut App) -> Entity {
    single::<With<EditorViewportCamera>>(app)
}

fn set_mode(app: &mut App, mode: InspectorMode) {
    app.world_mut()
        .run_operation_with::<SetInspectorMode>(SetInspectorMode::args(mode))
        .unwrap();
    app.update();
    app.update();
}

fn present(app: &mut App, presentation: InspectorPresentation) {
    app.world_mut()
        .run_operation_with::<SetPresentation>(SetPresentation::args(presentation))
        .unwrap();
    app.update();
    app.update();
}

pub(crate) fn cube(app: &mut App, at: Vec3) -> Entity {
    let mesh = app
        .world_mut()
        .resource_mut::<Assets<Mesh>>()
        .add(Mesh::from(Cuboid::new(1.0, 1.0, 1.0)));
    let cube = app
        .world_mut()
        .spawn((
            Name::new("Cube"),
            Mesh3d(mesh),
            Transform::from_translation(at),
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
            bevy_camera::visibility::InheritedVisibility::VISIBLE,
            bevy_camera::visibility::ViewVisibility::VISIBLE,
        ))
        .id();
    app.update();
    cube
}

pub(crate) fn point(app: &mut App, position: Vec2, action: PointerAction) {
    let camera = viewport_camera(app);
    let world = app.world_mut();
    let viewport = world.get::<EditorViewportCamera>(camera).unwrap().viewport;
    let pointer = *world.get::<PointerId>(viewport).unwrap();
    let target = world
        .get::<RenderTarget>(camera)
        .unwrap()
        .normalize(None)
        .unwrap();
    world.write_message(PointerInput::new(
        pointer,
        Location { target, position },
        action,
        Duration::ZERO,
    ));
    app.update();
}

fn press(app: &mut App, position: Vec2, button: PointerButton) {
    point(app, position, PointerAction::Press(button));
}

fn release(app: &mut App, position: Vec2, button: PointerButton) {
    point(app, position, PointerAction::Release(button));
}

pub(crate) fn click(app: &mut App, position: Vec2) {
    point(app, position, MOVE);
    press(app, position, PointerButton::Primary);
    release(app, position, PointerButton::Primary);
}

pub(crate) fn selected(app: &App) -> Option<Entity> {
    app.world()
        .resource::<InspectorSelection>()
        .0
        .as_ref()
        .map(|selection| selection.entity)
}

pub(crate) fn select(app: &mut App, entity: Entity) {
    app.world_mut().resource_mut::<InspectorSelection>().0 =
        Some(InspectableEntity::new(entity, InspectorSource::Local));
    app.update();
    app.update();
}

/// Moves the handles from where the drag started with `change`, like a drag on `axis` does.
pub(crate) fn hold_handles(
    app: &mut App,
    axis: TransformGizmoAxis,
    change: impl FnOnce(&mut Transform),
) {
    let world = app.world_mut();
    let mut pivots = world.query_filtered::<(Entity, &Transform), With<HandlePivot>>();
    let (pivot, at) = pivots.single(world).unwrap();
    let at = *at;
    let mut state = world.resource_mut::<TransformGizmoState>();
    if !state.active {
        state.active = true;
        state.axis = Some(axis);
        state.entity = Some(pivot);
        state.start_transform = at;
        world.run_system_cached(drag_selection).unwrap();
    }
    let mut at = world.resource::<TransformGizmoState>().start_transform;
    change(&mut at);
    world.entity_mut(pivot).insert(at);
    world.run_system_cached(drag_selection).unwrap();
    world.run_schedule(AfterDrag);
}

pub(crate) fn release_handles(app: &mut App) {
    *app.world_mut().resource_mut::<TransformGizmoState>() = TransformGizmoState::default();
    app.world_mut().run_system_cached(drag_selection).unwrap();
    app.world_mut().run_schedule(AfterDrag);
    app.update();
    app.update();
}

/// The systems that see what [`hold_handles`] did.
#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AfterDrag;

pub(crate) fn drag_handles(
    app: &mut App,
    axis: TransformGizmoAxis,
    change: impl FnOnce(&mut Transform),
) {
    hold_handles(app, axis, change);
    release_handles(app);
}

pub(crate) fn select_all(app: &mut App, entities: &[Entity]) {
    let entities = entities.to_vec();
    app.world_mut()
        .run_system_cached_with(
            |In(entities): In<Vec<Entity>>,
             mut also: ResMut<InspectorAlsoSelected>,
             mut selection: ResMut<InspectorSelection>| {
                let entities = entities.into_iter();
                also.select(
                    &mut selection,
                    entities.map(|entity| InspectableEntity::new(entity, InspectorSource::Local)),
                );
            },
            entities,
        )
        .unwrap();
    app.update();
    app.update();
}

pub(crate) fn all_selected(app: &App) -> Vec<Entity> {
    let world = app.world();
    world
        .resource::<InspectorAlsoSelected>()
        .all(world.resource::<InspectorSelection>())
        .map(|selected| selected.entity)
        .collect()
}

fn handles(app: &mut App) -> Option<Transform> {
    let world = app.world_mut();
    let mut pivots =
        world.query_filtered::<&Transform, (With<HandlePivot>, With<TransformGizmoFocus>)>();
    pivots.iter(world).next().copied()
}

fn assert_nothing_left(app: &mut App) {
    assert_eq!(count::<With<EditorViewportCamera>>(app), 0);
    assert_eq!(count::<With<ViewportNode>>(app), 0);
    assert_eq!(count::<With<EditorUiCamera>>(app), 0);
    assert_eq!(count::<With<UiTargetCamera>>(app), 0);
    assert_eq!(
        count::<With<bevy_dev_tools::infinite_grid::InfiniteGrid>>(app),
        0
    );
    assert_eq!(count::<With<TransformGizmoFocus>>(app), 0);
    assert_eq!(count::<With<TransformGizmoCamera>>(app), 0);
    let world = app.world();
    assert!(world.resource::<PausedCameras>().0.is_empty());
    assert!(!world
        .resource::<ActiveOperationContexts>()
        .is_active(EditorViewportPlugin::KEY_CONTEXT));
}

#[test]
fn the_viewport_comes_and_goes_with_the_presentation_and_the_mode() {
    let mut app = viewport_app();
    let subject = cube(&mut app, Vec3::ZERO);
    select(&mut app, subject);
    let app_camera = single::<(With<Camera3d>, Without<EditorViewportCamera>)>(&mut app);
    let shown = |app: &mut App| {
        assert_eq!(count::<With<EditorViewportCamera>>(app), 1);
        assert_eq!(count::<With<ViewportNode>>(app), 1);
        assert_eq!(count::<With<EditorUiCamera>>(app), 1);
        let world = app.world();
        assert_eq!(world.resource::<PausedCameras>().0, [app_camera]);
        assert!(world.get::<Camera>(app_camera).unwrap().is_active);
        assert!(handles(app).is_some());
    };
    shown(&mut app);

    set_mode(&mut app, InspectorMode::Preview);
    assert_nothing_left(&mut app);
    set_mode(&mut app, InspectorMode::Edit);
    shown(&mut app);

    present(&mut app, InspectorPresentation::Docked);
    assert_nothing_left(&mut app);
    assert_eq!(count::<With<CenterBodyNode>>(&mut app), 0);
    present(&mut app, EditorPlugin::PRESENTATION);
    shown(&mut app);

    app.world_mut().run_operation::<ToggleInspector>().unwrap();
    app.update();
    app.update();
    assert_nothing_left(&mut app);
}

#[test]
fn paused_cameras_are_inactive_only_for_the_renderer() {
    let mut world = World::new();
    let camera = world.spawn(Camera::default()).id();
    let inactive = world
        .spawn(Camera {
            is_active: false,
            ..Default::default()
        })
        .id();
    world.insert_resource(PausedCameras([camera, inactive].into()));
    world.clear_trackers();
    let active = |world: &World, camera| world.get::<Camera>(camera).unwrap().is_active;
    with_paused_cameras(&mut world, |world| {
        assert!(!active(world, camera));
        assert!(!active(world, inactive));
    });
    assert!(active(&world, camera));
    assert!(!active(&world, inactive));
    assert!(!world
        .entity(camera)
        .get_ref::<Camera>()
        .unwrap()
        .is_changed());
}

#[test]
fn the_camera_starts_at_the_apps_camera_and_remembers_where_it_was_moved() {
    let mut app = viewport_app();
    let pose = |app: &mut App| {
        let camera = viewport_camera(app);
        *app.world().get::<Transform>(camera).unwrap()
    };
    assert_eq!(pose(&mut app), Transform::from_xyz(0.0, 0.0, 5.0));

    let target = cube(&mut app, Vec3::new(3.0, 0.0, 0.0));
    select(&mut app, target);
    app.world_mut().run_operation::<FrameSelection>().unwrap();
    app.update();
    let framed = pose(&mut app);
    assert_eq!(framed.translation.x, 3.0);
    assert!(framed.translation.z > 1.0, "{framed:?}");

    set_mode(&mut app, InspectorMode::Preview);
    set_mode(&mut app, InspectorMode::Edit);
    assert_eq!(pose(&mut app), framed);
}

#[test]
fn an_app_without_a_camera_gets_a_viewport_and_a_2d_app_does_not() {
    let mut app = app_with(|_| {});
    let camera = viewport_camera(&mut app);
    let transform = *app.world().get::<Transform>(camera).unwrap();
    assert!((-transform.translation.normalize()).abs_diff_eq(*transform.forward(), 1e-3));
    set_mode(&mut app, InspectorMode::Preview);
    assert_eq!(count::<With<EditorViewportCamera>>(&mut app), 0);
    assert_eq!(count::<With<EditorUiCamera>>(&mut app), 1);

    let mut app = app_with(|app| {
        app.world_mut().spawn(Camera2d);
    });
    assert_nothing_left(&mut app);
}

#[test]
fn a_click_selects_what_is_under_the_pointer_and_a_click_on_nothing_clears() {
    let mut app = viewport_app();
    let cube = cube(&mut app, Vec3::ZERO);
    click(&mut app, CENTER);
    assert_eq!(selected(&app), Some(cube));
    click(&mut app, Vec2::new(5.0, 5.0));
    assert_eq!(selected(&app), None);
}

#[test]
fn a_drag_selects_nothing() {
    let mut app = viewport_app();
    cube(&mut app, Vec3::ZERO);
    let end = CENTER + Vec2::new(12.0, 0.0);
    point(&mut app, CENTER, MOVE);
    press(&mut app, CENTER, PointerButton::Primary);
    point(&mut app, end, MOVE);
    release(&mut app, end, PointerButton::Primary);
    assert_eq!(selected(&app), None);
}

#[test]
fn only_a_drag_that_starts_in_the_viewport_turns_the_camera() {
    let mut app = viewport_app();
    let camera = viewport_camera(&mut app);
    let start = *app.world().get::<Transform>(camera).unwrap();
    let delta = Vec2::new(40.0, 0.0);
    let drag = PointerAction::Move { delta };

    point(&mut app, CENTER, drag);
    for action in [
        PointerAction::Press(PointerButton::Secondary),
        drag,
        PointerAction::Release(PointerButton::Secondary),
    ] {
        let target = app
            .world()
            .get::<RenderTarget>(camera)
            .unwrap()
            .normalize(None)
            .unwrap();
        app.world_mut().write_message(PointerInput::new(
            PointerId::Mouse,
            Location {
                target,
                position: CENTER,
            },
            action,
            Duration::ZERO,
        ));
        app.update();
    }
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), start);

    press(&mut app, CENTER, PointerButton::Secondary);
    for _ in 0..4 {
        point(&mut app, CENTER, drag);
    }
    release(&mut app, CENTER, PointerButton::Secondary);
    let turned = *app.world().get::<Transform>(camera).unwrap();
    assert!(
        !turned.rotation.abs_diff_eq(start.rotation, 1e-3),
        "{turned:?}"
    );
}

#[test]
fn the_camera_stays_while_a_handle_is_held() {
    let mut app = viewport_app();
    let camera = viewport_camera(&mut app);
    let start = *app.world().get::<Transform>(camera).unwrap();
    app.world_mut().resource_mut::<TransformGizmoState>().active = true;
    let drag = PointerAction::Move {
        delta: Vec2::new(40.0, 0.0),
    };
    press(&mut app, CENTER, PointerButton::Secondary);
    point(&mut app, CENTER, drag);
    point(&mut app, CENTER, drag);
    assert_eq!(*app.world().get::<Transform>(camera).unwrap(), start);
}

#[test]
fn the_handles_follow_the_selection_and_move_it() {
    let mut app = viewport_app();
    let first = cube(&mut app, Vec3::ZERO);
    let second = cube(&mut app, Vec3::new(1.5, 0.0, 0.0));
    select(&mut app, second);
    assert_eq!(handles(&mut app).unwrap().translation.x, 1.5);
    select(&mut app, first);
    assert_eq!(handles(&mut app).unwrap().translation.x, 0.0);

    let camera = viewport_camera(&mut app);
    let world = app.world();
    assert!(world.get::<TransformGizmoCamera>(camera).is_some());
    let handle = world
        .get::<Camera>(camera)
        .unwrap()
        .world_to_viewport(world.get::<GlobalTransform>(camera).unwrap(), Vec3::X * 0.4)
        .unwrap();
    point(&mut app, handle, MOVE);
    app.update();
    let end = handle + Vec2::new(30.0, 0.0);
    press(&mut app, handle, PointerButton::Primary);
    point(&mut app, end, MOVE);
    release(&mut app, end, PointerButton::Primary);
    let at = app.world().get::<Transform>(first).unwrap().translation;
    assert!(at.x > 0.1 && at.y == 0.0 && at.z == 0.0, "{at}");
    assert_eq!(selected(&app), Some(first));
}

#[test]
fn a_press_on_a_handle_does_not_clear_the_selection() {
    let mut app = viewport_app();
    let empty = app.world_mut().spawn(Transform::default()).id();
    select(&mut app, empty);
    let camera = viewport_camera(&mut app);
    let world = app.world();
    let handle = world
        .get::<Camera>(camera)
        .unwrap()
        .world_to_viewport(world.get::<GlobalTransform>(camera).unwrap(), Vec3::Y * 0.4)
        .unwrap();
    point(&mut app, handle, MOVE);
    app.update();
    click(&mut app, handle);
    assert_eq!(selected(&app), Some(empty));
}

#[test]
fn the_apps_own_gizmo_comes_back_after_editing() {
    let mut app = hidden_app(|app| {
        app.world_mut().spawn(Camera3d::default());
    });
    let own = app
        .world_mut()
        .spawn((Transform::default(), TransformGizmoFocus))
        .id();
    app.world_mut()
        .resource_mut::<TransformGizmoSettings>()
        .mode = TransformGizmoMode::Rotate;
    show_editor(&mut app);
    let mode = |app: &App| app.world().resource::<TransformGizmoSettings>().mode;
    assert_eq!(mode(&app), TransformGizmoMode::Translate);
    assert!(app.world().get::<TransformGizmoFocus>(own).is_none());

    app.world_mut().run_operation::<ScaleTool>().unwrap();
    app.update();
    assert_eq!(mode(&app), TransformGizmoMode::Scale);
    set_mode(&mut app, InspectorMode::Preview);
    assert_eq!(mode(&app), TransformGizmoMode::Rotate);
    assert!(app.world().get::<TransformGizmoFocus>(own).is_some());
    set_mode(&mut app, InspectorMode::Edit);
    assert_eq!(mode(&app), TransformGizmoMode::Scale);
}

#[test]
fn the_mouse_over_the_viewport_is_hidden_from_the_app() {
    let mut app = viewport_app();
    app.world_mut().spawn(PointerId::Mouse);
    let viewport = single::<With<EditorViewport>>(&mut app);
    let window = single::<With<PrimaryWindow>>(&mut app);
    let camera = viewport_camera(&mut app);
    let press_over = |app: &mut App, over: Entity, button: MouseButton| {
        let hits = Vec::from([(over, HitData::new(camera, 0.0, None, None))]);
        app.world_mut()
            .write_message(PointerHits::new(PointerId::Mouse, hits, 1.0));
        app.world_mut().write_message(MouseButtonInput {
            button,
            state: ButtonState::Pressed,
            window,
            timestamp: Default::default(),
        });
        app.update();
        app.world()
            .resource::<ButtonInput<MouseButton>>()
            .pressed(button)
    };
    assert!(!press_over(&mut app, viewport, MouseButton::Right));
    set_mode(&mut app, InspectorMode::Preview);
    assert!(press_over(&mut app, window, MouseButton::Middle));
}

#[test]
fn the_grid_can_be_hidden() {
    let mut app = viewport_app();
    let grids = count::<With<bevy_dev_tools::infinite_grid::InfiniteGrid>>;
    assert_eq!(grids(&mut app), 1);
    app.world_mut().run_operation::<ToggleGrid>().unwrap();
    app.update();
    assert_eq!(grids(&mut app), 0);
    app.world_mut().run_operation::<ToggleGrid>().unwrap();
    app.update();
    assert_eq!(grids(&mut app), 1);
}

#[test]
fn the_tool_buttons_show_the_current_tool() {
    let mut app = viewport_app();
    let variants = |app: &mut App| {
        let world = app.world_mut();
        world
            .query::<(&ToolChoice, &ButtonVariant)>()
            .iter(world)
            .filter(|(_, variant)| **variant == ButtonVariant::Primary)
            .map(|(choice, _)| *choice)
            .filter(|choice| matches!(choice, ToolChoice::Tool(_)))
            .collect::<Vec<_>>()
    };
    app.update();
    assert_eq!(variants(&mut app), [ToolChoice::Tool(EditorTool::Move)]);
    app.world_mut().run_operation::<RotateTool>().unwrap();
    app.update();
    assert_eq!(variants(&mut app), [ToolChoice::Tool(EditorTool::Rotate)]);
}

#[test]
fn an_app_can_add_and_remove_tools_of_the_scene_pane() {
    #[derive(Component, Clone, Default)]
    struct Measure;

    let mut app = viewport_app();
    app.add_scene_pane_tool(
        "test.measure",
        ScenePaneTool::new(5, || bsn! { Measure Node }),
    )
    .remove_scene_pane_tool(ScenePaneTools::GRID);
    app.update();
    let tool = single::<With<Measure>>(&mut app);
    let world = app.world();
    let slot = world.get::<ChildOf>(tool).unwrap().parent();
    let children = world.get::<Children>(slot).unwrap();
    let tools = world.resource::<ScenePaneTools>();
    assert_eq!(
        tools.keys(ScenePaneToolSide::Right),
        [
            ScenePaneTools::OVERLAYS,
            ScenePaneTools::OVERLAY_MENU,
            ScenePaneTools::GRID_MENU
        ]
    );
    assert_eq!(tools.keys(ScenePaneToolSide::Middle)[1], "test.measure");
    assert_eq!(children[1], tool);
}

#[test]
fn tools_next_to_each_other_in_a_group_are_joined() {
    let mut app = viewport_app();
    let sizes = |app: &mut App| {
        let world = app.world_mut();
        let mut groups = world.query_filtered::<&Children, With<FeathersButtonGroup>>();
        let mut slots = world.query::<(&ScenePaneToolSlot, &Children)>();
        let (_, tools) = slots
            .iter(world)
            .find(|(slot, _)| slot.0 == ScenePaneToolSide::Middle)
            .unwrap();
        tools
            .iter()
            .filter_map(|tool| Some(groups.get(world, tool).ok()?.len()))
            .collect::<Vec<_>>()
    };
    assert_eq!(sizes(&mut app), [4, 2]);
    let world = app.world_mut();
    let mut tools = world.query::<(Entity, &ToolChoice, &ButtonVariant)>();
    let kept = tools.iter(world).map(|(tool, ..)| tool).collect::<Vec<_>>();
    app.add_scene_pane_tool(
        "test.measure",
        ScenePaneTool::new(35, || bsn! { Node }).in_group(ScenePaneTools::TOOLS),
    );
    app.update();
    assert_eq!(sizes(&mut app), [5, 2]);
    assert!(kept
        .iter()
        .all(|tool| app.world().get_entity(*tool).is_ok()));
}

fn press_key(app: &mut App, key: char) {
    let window = single::<With<PrimaryWindow>>(app);
    app.world_mut().write_message(KeyboardInput {
        key_code: KeyCode::Unidentified(NativeKeyCode::Unidentified),
        logical_key: Key::Character(key.to_string().into()),
        state: ButtonState::Pressed,
        text: None,
        repeat: false,
        window,
        timestamp: Duration::ZERO,
    });
    app.update();
}

#[test]
fn keys_choose_a_tool_and_hide_the_grid_only_while_the_viewport_is_shown() {
    let mut app = viewport_app();
    let state = |app: &App| {
        let world = app.world();
        (
            world.resource::<EditorHandles>().tool,
            world.resource::<EditorGrid>().shown,
        )
    };
    press_key(&mut app, 'g');
    assert_eq!(state(&app), (EditorTool::Move, false));
    press_key(&mut app, 'e');
    assert_eq!(state(&app), (EditorTool::Rotate, false));
    press_key(&mut app, 'q');
    assert_eq!(state(&app), (EditorTool::Select, false));

    set_mode(&mut app, InspectorMode::Preview);
    let before = state(&app);
    press_key(&mut app, 'g');
    press_key(&mut app, 'r');
    assert_eq!(state(&app), before);
}

#[test]
fn a_viewport_in_a_panel_has_a_camera_and_a_light_of_its_own() {
    let mut app = app_with(|app| {
        app.add_plugins(EditorScenePlugin);
        app.register_inspector_panel(
            "test.second",
            InspectorPanel::new(
                "Second",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                || editor_viewport("second"),
            ),
        );
    });
    let world = app.world_mut();
    let scene = open_scene(world, "#Room\n").unwrap();
    world.entity_mut(scene).insert(EditorDocument::new("room"));
    activate_document(world, scene);
    for _ in 0..3 {
        app.update();
    }
    let world = app.world_mut();
    let mut keys: Vec<_> = world
        .query::<(&EditorViewportCamera, &RenderTarget)>()
        .iter(world)
        .map(|(camera, target)| (camera.key.clone(), target.as_image().unwrap().id()))
        .collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(keys.len(), 2);
    assert_eq!((&*keys[0].0, &*keys[1].0), ("scene", "second"));
    assert_ne!(keys[0].1, keys[1].1);
    let world = app.world_mut();
    let mut lights = world.query_filtered::<&RenderLayers, With<DirectionalLight>>();
    let lights = lights.iter(world).cloned().collect::<Vec<_>>();
    let mut cameras = world.query_filtered::<&RenderLayers, With<EditorViewportCamera>>();
    for camera in cameras.iter(world) {
        let seen = lights.iter().filter(|light| light.intersects(camera));
        assert_eq!(seen.count(), 1);
    }
    assert_eq!(count::<With<TransformGizmoCamera>>(&mut app), 1);

    present(&mut app, InspectorPresentation::Docked);
    assert_nothing_left(&mut app);
}
