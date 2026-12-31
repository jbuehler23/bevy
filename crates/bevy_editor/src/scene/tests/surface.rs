use core::time::Duration;

use bevy_asset::{AssetServer, RenderAssetUsages};
use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, ViewVisibility, Visibility},
};
use bevy_feathers::controls::FeathersTooltipContent;
use bevy_input::{
    keyboard::{Key, KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_input_focus::{FocusCause, InputDispatchPlugin, InputFocus};
use bevy_inspector::InspectorLocked;
use bevy_math::{EulerRot, Quat};
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
};
use bevy_scene::prelude::*;
use bevy_transform::components::GlobalTransform;
use bevy_ui::{widget::Text, Display, Node};
use bevy_ui_widgets::{ListBox, ListBoxPlugin, TreeItem, TreePlugin};
use bevy_window::PrimaryWindow;

use super::{
    operations::{of, run, steps, undo},
    several::{named, open_room, room_app},
    *,
};
use crate::{
    scene::notice::{notify, NoticeText},
    tests::{single, text_under},
    viewport::tests::{all_selected, select_all},
    EditorSnapping, EditorViewport,
};

const YARD: &str = "#Yard
Transform
Children [
    #Floor
    Transform {
        translation: Vec3 { y: -0.5 },
        scale: Vec3 { x: 20.0, z: 20.0 },
    }
    --
    #Table
    Transform {
        translation: Vec3 { x: 4.0, y: 0.5 },
        scale: Vec3 { x: 2.0, z: 2.0 },
    }
    --
    #Low
    Transform { translation: Vec3 { y: 2.0 } }
    --
    #High
    Transform { translation: Vec3 { x: 0.25, y: 5.0 } }
    --
    #Over
    Transform { translation: Vec3 { x: 5.25, y: 3.0 } }
    --
    #Away
    Transform { translation: Vec3 { x: 50.0, y: 3.0 } }
    --
    #Lamp
    Transform { translation: Vec3 { z: 3.0, y: 4.0 } }
]
";

/// A yard in which everything but the lamp is a cube of one meter before it is scaled.
fn yard_app() -> (App, Entity) {
    let (mut app, _) = room_app();
    let yard = open_room(&mut app, YARD, "yard.bsn");
    let world = app.world_mut();
    let cube = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
    let cube = world.resource_mut::<Assets<Mesh>>().add(cube);
    for entity in named(
        &app,
        yard,
        ["Floor", "Table", "Low", "High", "Over", "Away"],
    ) {
        let preview = preview_of(app.world(), entity).unwrap();
        app.world_mut().entity_mut(preview).insert((
            Mesh3d(cube.clone()),
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
            Visibility::Visible,
            InheritedVisibility::VISIBLE,
            ViewVisibility::VISIBLE,
        ));
    }
    app.update();
    app.update();
    (app, yard)
}

fn seen(app: &App, entity: Entity) -> Transform {
    let preview = preview_of(app.world(), entity).unwrap();
    *app.world().get::<Transform>(preview).unwrap()
}

fn assert_near(is: Vec3, expected: Vec3) {
    assert!(is.abs_diff_eq(expected, 2e-3), "{is} is not {expected}");
}

fn drop_selected(app: &mut App, entities: &[Entity]) -> OperationOutcome {
    select_all(app, entities);
    run::<DropToSurface>(app, OperationArgs::new())
}

fn notice(app: &mut App) -> Option<String> {
    let world = app.world_mut();
    let mut items = world.query_filtered::<(&Text, &ChildOf), With<NoticeText>>();
    let (text, parent) = items.single(world).unwrap();
    let node = world.get::<Node>(parent.parent()).unwrap();
    (node.display != Display::None).then(|| text.0.clone())
}

#[test]
fn entities_fall_in_one_step_and_land_on_each_other() {
    let (mut app, yard) = yard_app();
    let before = text(&app, yard);
    let [low, high] = named(&app, yard, ["Low", "High"]);
    let outcome = drop_selected(&mut app, &[high, low]);
    assert_eq!(outcome, OperationOutcome::Finished);
    assert_near(seen(&app, low).translation, Vec3::new(0.0, 0.5, 0.0));
    assert_near(seen(&app, high).translation, Vec3::new(0.25, 1.5, 0.0));
    assert_eq!(steps(&app, yard), ["Drop 2 Entities"]);
    assert_eq!(all_selected(&app), [high, low]);
    assert!(text(&app, yard).contains("translation: Vec3 { y: 0.5 }"));
    undo(&mut app);
    assert_eq!(text(&app, yard), before);
    assert_near(seen(&app, high).translation, Vec3::new(0.25, 5.0, 0.0));
}

#[test]
fn an_entity_lands_on_an_edge_that_none_of_its_corners_are_over() {
    let (mut app, yard) = yard_app();
    let [over, low] = named(&app, yard, ["Over", "Low"]);
    drop_selected(&mut app, &[over]);
    assert_near(seen(&app, over).translation, Vec3::new(5.25, 1.5, 0.0));

    let place = |app: &mut App, x: f32, scale: f32| {
        let preview = preview_of(app.world(), low).unwrap();
        let mut transform = app.world_mut().get_mut::<Transform>(preview).unwrap();
        *transform = Transform::from_xyz(x, 9.0, 0.0).with_scale(Vec3::splat(scale));
        app.update();
    };
    place(&mut app, 4.0, 6.0);
    drop_selected(&mut app, &[low]);
    assert_near(seen(&app, low).translation, Vec3::new(4.0, 5.0, 0.0));
}

#[test]
fn an_entity_with_nothing_below_stays_and_says_so() {
    let (mut app, yard) = yard_app();
    let before = text(&app, yard);
    let [away, low] = named(&app, yard, ["Away", "Low"]);
    assert_eq!(notice(&mut app), None);
    select_all(&mut app, &[away]);
    let world = app.world_mut();
    let (outcome, reply) = world
        .run_operation_for_reply(DropToSurface::ID, OperationArgs::new())
        .unwrap();
    assert_eq!(outcome, OperationOutcome::Canceled);
    app.update();
    assert_eq!(reply.problem.as_deref(), Some("Nothing is below Away"));
    assert_eq!(notice(&mut app).as_deref(), Some("Nothing is below Away"));
    assert_eq!(text(&app, yard), before);
    assert!(steps(&app, yard).is_empty());

    let outcome = drop_selected(&mut app, &[away, low]);
    assert_eq!(outcome, OperationOutcome::Finished);
    assert_eq!(notice(&mut app).as_deref(), Some("Nothing is below Away"));
    assert_eq!(steps(&app, yard), ["Drop Low"]);
    assert_near(seen(&app, away).translation, Vec3::new(50.0, 3.0, 0.0));

    drop_selected(&mut app, &[low]);
    assert_eq!(notice(&mut app), None);
    assert_eq!(steps(&app, yard), ["Drop Low"]);
}

#[test]
fn the_tooltip_of_a_notice_has_its_whole_text() {
    let (mut app, _) = yard_app();
    let long = "Nothing is below ".to_owned() + &"A Very Long Name".repeat(20);
    notify(app.world_mut(), long.clone());
    app.update();
    let owner = {
        let mut texts = app
            .world_mut()
            .query_filtered::<&ChildOf, With<NoticeText>>();
        texts.single(app.world()).unwrap().parent()
    };
    let content = app.world().get::<FeathersTooltipContent>(owner).unwrap();
    let content = (content.builder.clone())(owner, app.world());
    let tooltip = bsn! { Node Children [ {content} ] };
    let tooltip = app.world_mut().spawn_scene(tooltip).unwrap().id();
    assert!(text_under(app.world(), tooltip).contains(&long));
}

#[test]
fn an_entity_that_draws_nothing_falls_with_its_origin() {
    let (mut app, yard) = yard_app();
    let [lamp, low] = named(&app, yard, ["Lamp", "Low"]);
    run::<DropToSurface>(&mut app, of(lamp));
    assert_near(seen(&app, lamp).translation, Vec3::new(0.0, 0.0, 3.0));
    assert_near(seen(&app, low).translation, Vec3::new(0.0, 2.0, 0.0));
}

#[test]
fn an_aligned_entity_is_turned_to_the_slope_below_it_and_stays_there() {
    let (mut app, yard) = yard_app();
    let [low, floor] = named(&app, yard, ["Low", "Floor"]);
    let tilt = Quat::from_rotation_z(0.4);
    let preview = preview_of(app.world(), floor).unwrap();
    let world = app.world_mut();
    world.get_mut::<Transform>(preview).unwrap().rotation = tilt;
    world.resource_mut::<EditorSnapping>().align = true;
    app.update();
    drop_selected(&mut app, &[low]);
    let landed = seen(&app, low);
    assert_near(landed.rotation * Vec3::Y, tilt * Vec3::Y);
    let on_slope = (landed.translation - Vec3::Y * -0.5).dot(tilt * Vec3::Y);
    assert!((on_slope - 1.0).abs() < 2e-3, "{landed:?}");
    assert_eq!((landed.translation.x, landed.translation.z), (0.0, 0.0));

    drop_selected(&mut app, &[low]);
    assert_near(seen(&app, low).translation, landed.translation);
}

#[test]
fn an_aligned_entity_over_level_ground_rests_on_what_it_meets_first() {
    let (mut app, yard) = yard_app();
    let [over] = named(&app, yard, ["Over"]);
    app.world_mut().resource_mut::<EditorSnapping>().align = true;
    drop_selected(&mut app, &[over]);
    let landed = seen(&app, over);
    assert_near(landed.translation, Vec3::new(5.25, 1.5, 0.0));
    assert_eq!(landed.rotation, Quat::IDENTITY);
}

#[test]
fn hidden_entities_hold_nothing_and_locked_ones_do_not_fall() {
    let (mut app, yard) = yard_app();
    let [over, table, low] = named(&app, yard, ["Over", "Table", "Low"]);
    app.world_mut().entity_mut(low).insert(InspectorLocked);
    select_all(&mut app, &[low]);
    let world = app.world_mut();
    assert!(world.run_operation::<DropToSurface>().is_err());

    app.world_mut().entity_mut(table).insert(InspectorLocked);
    drop_selected(&mut app, &[over]);
    assert_near(seen(&app, over).translation, Vec3::new(5.25, 1.5, 0.0));
    run::<HideEntity>(&mut app, of(table));
    drop_selected(&mut app, &[over]);
    assert_near(seen(&app, over).translation, Vec3::new(5.25, 0.5, 0.0));
}

fn put(app: &mut App, entity: Entity, at: Transform) {
    let preview = preview_of(app.world(), entity).unwrap();
    *app.world_mut().get_mut::<Transform>(preview).unwrap() = at;
    app.update();
    app.update();
}

fn place_of(app: &App, entity: Entity) -> GlobalTransform {
    let preview = preview_of(app.world(), entity).unwrap();
    *app.world().get::<GlobalTransform>(preview).unwrap()
}

fn corners_of(place: GlobalTransform) -> impl Iterator<Item = Vec3> {
    (0..8).map(move |corner| {
        let side = |bit: usize| if corner & bit == 0 { -0.5 } else { 0.5 };
        place.transform_point(Vec3::new(side(1), side(2), side(4)))
    })
}

fn give_mesh(app: &mut App, entity: Entity, mesh: Mesh) {
    let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(mesh);
    let preview = preview_of(app.world(), entity).unwrap();
    app.world_mut().entity_mut(preview).insert(Mesh3d(mesh));
}

#[test]
fn a_mesh_without_data_in_the_main_world_falls_with_its_bounds() {
    let (mut app, yard) = yard_app();
    let [low, table] = named(&app, yard, ["Low", "Table"]);
    let mut mesh = Mesh::from(Cuboid::new(1.0, 1.0, 1.0));
    mesh.asset_usage = RenderAssetUsages::RENDER_WORLD;
    mesh.take_gpu_data().unwrap();
    give_mesh(&mut app, low, mesh);
    drop_selected(&mut app, &[low]);
    assert_near(seen(&app, low).translation, Vec3::new(0.0, 0.5, 0.0));

    put(
        &mut app,
        low,
        Transform::from_xyz(-4.0, 9.0, 0.0).with_scale(Vec3::splat(6.0)),
    );
    put(&mut app, table, Transform::from_xyz(-4.0, 0.5, 0.0));
    drop_selected(&mut app, &[low]);
    assert_near(seen(&app, low).translation, Vec3::new(-4.0, 4.0, 0.0));
}

#[test]
fn an_entity_that_reaches_into_the_floor_is_lifted_onto_it() {
    let (mut app, yard) = yard_app();
    let [low, table] = named(&app, yard, ["Low", "Table"]);
    let cellar = Transform::from_xyz(0.0, -10.0, 0.0).with_scale(Vec3::new(20.0, 1.0, 20.0));
    for has_cellar in [false, true] {
        if has_cellar {
            put(&mut app, table, cellar);
        }
        for height in [0.45, 0.3, 0.0, -0.2, -0.45] {
            put(&mut app, low, Transform::from_xyz(0.0, height, 0.0));
            drop_selected(&mut app, &[low]);
            assert_near(seen(&app, low).translation, Vec3::new(0.0, 0.5, 0.0));
            assert_eq!(notice(&mut app), None);
        }
    }
}

#[test]
fn an_entity_with_its_origin_at_its_foot_is_lifted_out_of_a_slope() {
    let (mut app, yard) = yard_app();
    let [low, floor] = named(&app, yard, ["Low", "Floor"]);
    let foot = Mesh::from(Cuboid::new(1.0, 1.0, 1.0)).translated_by(Vec3::Y * 0.5);
    give_mesh(&mut app, low, foot);
    let slope = Quat::from_rotation_z(0.4);
    put(
        &mut app,
        floor,
        Transform::from_xyz(0.0, -0.5, 0.0)
            .with_rotation(slope)
            .with_scale(Vec3::new(20.0, 1.0, 20.0)),
    );
    put(&mut app, low, Transform::from_xyz(0.0, 3.0, 0.0));
    drop_selected(&mut app, &[low]);
    let landed = seen(&app, low).translation;
    for height in [0.0, -0.3, -0.8] {
        put(&mut app, low, Transform::from_xyz(0.0, height, 0.0));
        drop_selected(&mut app, &[low]);
        assert_near(seen(&app, low).translation, landed);
    }
}

#[test]
fn an_entity_that_stands_on_the_floor_does_not_get_onto_what_is_over_it() {
    let (mut app, yard) = yard_app();
    let [low, table] = named(&app, yard, ["Low", "Table"]);
    let stands = Vec3::new(4.0, 0.5, 0.0);
    for height in [0.7, 0.9, 1.0, 1.1, 3.0] {
        let roof = Transform::from_xyz(4.0, height, 0.0).with_scale(Vec3::new(3.0, 0.1, 3.0));
        put(&mut app, table, roof);
        put(&mut app, low, Transform::from_translation(stands));
        drop_selected(&mut app, &[low]);
        assert_near(seen(&app, low).translation, stands);
    }
}

#[test]
fn an_entity_does_not_land_on_what_is_only_beside_it() {
    let (mut app, yard) = yard_app();
    let [low, high] = named(&app, yard, ["Low", "High"]);
    put(&mut app, low, Transform::from_xyz(1.0, 0.5, 0.0));
    put(&mut app, high, Transform::from_xyz(0.0, 5.0, 0.0));
    drop_selected(&mut app, &[high]);
    assert_near(seen(&app, high).translation, Vec3::new(0.0, 0.5, 0.0));
}

#[test]
fn a_hidden_entity_falls_with_its_own_shape() {
    let (mut app, yard) = yard_app();
    let [low] = named(&app, yard, ["Low"]);
    run::<HideEntity>(&mut app, of(low));
    app.update();
    drop_selected(&mut app, &[low]);
    assert_near(seen(&app, low).translation, Vec3::new(0.0, 0.5, 0.0));
}

#[test]
fn an_entity_with_a_mesh_that_is_loading_stays_and_says_so() {
    let (mut app, yard) = yard_app();
    let [low, high] = named(&app, yard, ["Low", "High"]);
    select_all(&mut app, &[high, low]);
    let mesh = app.world().resource::<AssetServer>().load("late.mesh");
    let preview = preview_of(app.world(), low).unwrap();
    app.world_mut().entity_mut(preview).insert(Mesh3d(mesh));
    app.world_mut().run_operation::<DropToSurface>().unwrap();
    assert_near(seen(&app, low).translation, Vec3::new(0.0, 2.0, 0.0));
    assert_eq!(steps(&app, yard), ["Drop High"]);
    app.update();
    assert_eq!(notice(&mut app).as_deref(), Some("Low is still loading"));
}

/// Opens a yard with a floor and a cube below a parent with the scale `scale`.
fn open_below(app: &mut App, scale: &str) -> [Entity; 2] {
    let scene = format!(
        "#Yard
Transform
Children [
    #Floor
    Transform {{ translation: Vec3 {{ y: -0.5 }}, scale: Vec3 {{ x: 20.0, z: 20.0 }} }}
    --
    #Group
    Transform {{ translation: Vec3 {{ y: 4.0 }}, scale: Vec3 {{ {scale} }} }}
    Children [
        #Child
        Transform
    ]
]
"
    );
    let yard = open_room(app, &scene, "below.bsn");
    let [floor, child] = named(app, yard, ["Floor", "Child"]);
    for entity in [floor, child] {
        give_mesh(app, entity, Mesh::from(Cuboid::new(1.0, 1.0, 1.0)));
        let preview = preview_of(app.world(), entity).unwrap();
        app.world_mut().entity_mut(preview).insert((
            Aabb::from_min_max(Vec3::splat(-0.5), Vec3::splat(0.5)),
            Visibility::Visible,
            InheritedVisibility::VISIBLE,
            ViewVisibility::VISIBLE,
        ));
    }
    app.update();
    app.update();
    [floor, child]
}

#[test]
fn an_aligned_entity_stands_on_a_slope_below_a_stretched_parent() {
    let (mut app, _) = yard_app();
    let [floor, child] = open_below(&mut app, "x: 4.0, z: 0.5");
    let slope = Quat::from_euler(EulerRot::XYZ, 0.2, 0.0, 0.4);
    let mut ground = seen(&app, floor);
    ground.rotation = slope;
    put(&mut app, floor, ground);
    app.world_mut().resource_mut::<EditorSnapping>().align = true;
    drop_selected(&mut app, &[child]);
    app.update();

    let normal = slope * Vec3::Y;
    let place = place_of(&app, child);
    let up = place.affine().transform_vector3(Vec3::Y).normalize();
    assert!(up.angle_between(normal) < 3e-3, "{up} is not {normal}");
    let heights = corners_of(place).map(|corner| (corner - ground.translation).dot(normal) - 0.5);
    let lowest = heights.fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 3e-3, "{lowest}");
}

#[test]
fn an_entity_below_a_turned_and_mirrored_parent_lands_with_its_lowest_corner() {
    let (mut app, _) = yard_app();
    let [_, child] = open_below(&mut app, "x: -3.0, y: 0.5, z: 2.0");
    let preview = preview_of(app.world(), child).unwrap();
    let group = app.world().get::<ChildOf>(preview).unwrap().parent();
    let turn = Quat::from_euler(EulerRot::XYZ, 0.7, 0.3, 1.1);
    app.world_mut()
        .get_mut::<Transform>(group)
        .unwrap()
        .rotation = turn;
    app.update();
    let before = place_of(&app, child).translation();
    drop_selected(&mut app, &[child]);
    app.update();
    let place = place_of(&app, child);
    let after = place.translation();
    assert_near(after.with_y(before.y), before);
    let lowest = corners_of(place).map(|corner| corner.y);
    let lowest = lowest.fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 3e-3, "{lowest}");
}

#[test]
fn nothing_falls_during_a_drag_of_the_handles() {
    let (mut app, yard) = yard_app();
    let before = text(&app, yard);
    let [low] = named(&app, yard, ["Low"]);
    select_all(&mut app, &[low]);
    hold_handles(&mut app, TransformGizmoAxis::X, |at| {
        at.translation.x += 1.0;
    });
    let world = app.world_mut();
    let (outcome, reply) = world
        .run_operation_for_reply(DropToSurface::ID, OperationArgs::new())
        .unwrap();
    assert_eq!(outcome, OperationOutcome::Canceled);
    let problem = "The handles are being dragged";
    assert_eq!(reply.problem.as_deref(), Some(problem));
    assert_near(seen(&app, low).translation, Vec3::new(1.0, 2.0, 0.0));
    release_handles(&mut app);
    assert_eq!(steps(&app, yard), ["Move Low"]);
    undo(&mut app);
    assert_eq!(text(&app, yard), before);
}

#[test]
fn an_entity_below_a_parent_with_a_scale_of_zero_stays_and_says_so() {
    let (mut app, _) = yard_app();
    let [_, child] = open_below(&mut app, "y: 0.0");
    let outcome = drop_selected(&mut app, &[child]);
    assert_eq!(outcome, OperationOutcome::Canceled);
    assert_eq!(seen(&app, child), Transform::IDENTITY);
    let problem = "Child is below a parent with a scale of zero";
    assert_eq!(notice(&mut app).as_deref(), Some(problem));
}

#[test]
fn the_end_key_drops_unless_the_focused_widget_uses_it() {
    let (mut app, yard) = yard_app();
    InputDispatchPlugin.build(&mut app);
    TreePlugin.build(&mut app);
    ListBoxPlugin.build(&mut app);
    let before = text(&app, yard);
    let [low] = named(&app, yard, ["Low"]);
    select_all(&mut app, &[low]);
    let world = app.world_mut();
    let mut rows = world.query_filtered::<Entity, With<TreeItem>>();
    let row = rows.iter(world).next().unwrap();
    let mut viewports = world.query_filtered::<Entity, With<EditorViewport>>();
    let viewport = viewports.iter(world).next().unwrap();
    let list = world.spawn(ListBox).id();

    for focused in [row, list] {
        focus(&mut app, focused);
        press(&mut app, KeyCode::End);
        assert_eq!(text(&app, yard), before);
    }
    for focused in [Some(viewport), None] {
        match focused {
            Some(focused) => focus(&mut app, focused),
            None => app.world_mut().resource_mut::<InputFocus>().clear(),
        }
        select_all(&mut app, &[low]);
        press(&mut app, KeyCode::End);
        assert_eq!(steps(&app, yard), ["Drop Low"]);
        undo(&mut app);
    }
}

fn focus(app: &mut App, entity: Entity) {
    let mut focus = app.world_mut().resource_mut::<InputFocus>();
    focus.set(entity, FocusCause::Navigated);
}

fn press(app: &mut App, key_code: KeyCode) {
    let window = single::<With<PrimaryWindow>>(app);
    for state in [ButtonState::Pressed, ButtonState::Released] {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key: Key::End,
            state,
            text: None,
            repeat: false,
            window,
            timestamp: Duration::ZERO,
        });
        app.update();
    }
}
