use bevy_camera::visibility::{InheritedVisibility, ViewVisibility, Visibility};
use bevy_inspector::InspectorLocked;
use bevy_math::Quat;

use super::{
    selection::{hold_key, screen},
    *,
};
use crate::viewport::snapping::HeldModifiers;

/// A viewport that looks down on a floor of ten meters, whose top is the ground.
fn floor_app() -> App {
    let mut app = app_with(|app| {
        app.world_mut().spawn((
            Camera3d::default(),
            Transform::from_xyz(0.0, 9.0, 9.0).looking_at(Vec3::ZERO, Vec3::Y),
        ));
    });
    let mut snapping = app.world_mut().resource_mut::<EditorSnapping>();
    snapping.surface = true;
    let floor = block(&mut app, Vec3::Y * -0.5, Vec3::new(10.0, 1.0, 10.0));
    app.world_mut().entity_mut(floor).insert(Name::new("Floor"));
    app
}

fn block(app: &mut App, at: Vec3, size: Vec3) -> Entity {
    let block = cube(app, at);
    change(app, block, |transform| transform.scale = size);
    block
}

fn change(app: &mut App, entity: Entity, change: impl FnOnce(&mut Transform)) {
    change(&mut app.world_mut().get_mut::<Transform>(entity).unwrap());
    app.update();
}

fn at(app: &App, entity: Entity) -> Transform {
    *app.world().get::<Transform>(entity).unwrap()
}

/// Drags the move handles so that the pointer is over `target`.
fn aim(app: &mut App, target: Vec3) {
    let position = screen(app, target);
    if !app.world().resource::<TransformGizmoState>().active {
        point(app, Vec2::new(3.0, 3.0), MOVE);
        hold_handles(app, TransformGizmoAxis::View, |_| {});
    }
    let camera = viewport_camera(app);
    let world = app.world_mut();
    let viewport = world.get::<EditorViewportCamera>(camera).unwrap().viewport;
    let mut pointer = world.get_mut::<PointerLocation>(viewport).unwrap();
    pointer.location.as_mut().unwrap().position = position;
    hold_handles(app, TransformGizmoAxis::View, |at| {
        at.translation += Vec3::new(0.3, 0.7, -0.2);
    });
}

fn assert_near(is: Vec3, expected: Vec3) {
    assert!(is.abs_diff_eq(expected, 3e-3), "{is} is not {expected}");
}

#[test]
fn what_is_dragged_stands_on_the_surface_under_the_pointer() {
    let mut app = floor_app();
    block(&mut app, Vec3::new(2.0, 0.5, 0.0), Vec3::new(2.0, 1.0, 2.0));
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    aim(&mut app, Vec3::new(-1.0, 0.0, 1.0));
    assert_near(at(&app, dragged).translation, Vec3::new(-1.0, 0.5, 1.0));
    aim(&mut app, Vec3::new(2.0, 1.0, 0.0));
    assert_near(at(&app, dragged).translation, Vec3::new(2.0, 1.5, 0.0));
    let on_block = handles(&mut app).unwrap();
    assert_near(on_block.translation, Vec3::new(2.0, 1.5, 0.0));
    release_handles(&mut app);
    assert_near(at(&app, dragged).translation, Vec3::new(2.0, 1.5, 0.0));
}

#[test]
fn shift_turns_it_the_other_way_round_during_a_drag() {
    let mut app = floor_app();
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    let moved_by_handles = Vec3::new(-1.7, 3.7, -0.2);
    let on_floor = Vec3::new(1.0, 0.5, 1.0);
    let target = Vec3::new(1.0, 0.0, 1.0);
    aim(&mut app, target);
    assert_near(at(&app, dragged).translation, on_floor);
    app.world_mut().resource_mut::<HeldModifiers>().0.shift = true;
    aim(&mut app, target);
    assert_near(at(&app, dragged).translation, moved_by_handles);
    app.world_mut().resource_mut::<EditorSnapping>().surface = false;
    aim(&mut app, target);
    assert_near(at(&app, dragged).translation, on_floor);
    app.world_mut().resource_mut::<HeldModifiers>().0.shift = false;
    aim(&mut app, target);
    assert_near(at(&app, dragged).translation, moved_by_handles);
}

#[test]
fn a_press_on_a_handle_moves_nothing_before_the_pointer_does() {
    let mut app = floor_app();
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    point(&mut app, CENTER, MOVE);
    hold_handles(&mut app, TransformGizmoAxis::View, |_| {});
    assert_eq!(at(&app, dragged).translation, Vec3::new(-2.0, 3.0, 0.0));
}

#[test]
fn an_aligned_entity_stands_upright_on_a_slope_and_keeps_its_turn() {
    let mut app = floor_app();
    let slope = block(&mut app, Vec3::new(2.0, 0.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
    let tilt = Quat::from_rotation_z(0.5);
    change(&mut app, slope, |transform| transform.rotation = tilt);
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    let own = Quat::from_rotation_y(0.4);
    change(&mut app, dragged, |transform| transform.rotation = own);
    select(&mut app, dragged);

    let normal = tilt * Vec3::Y;
    let on_slope = Vec3::new(2.0, 0.0, 0.0) + normal * 0.5;
    aim(&mut app, on_slope);
    let upright = at(&app, dragged);
    assert_eq!(upright.rotation, own);
    assert_near(upright.translation, on_slope + Vec3::Y * 0.5);

    app.world_mut().resource_mut::<EditorSnapping>().align = true;
    aim(&mut app, on_slope);
    let aligned = at(&app, dragged);
    assert_near(aligned.rotation * Vec3::Y, normal);
    assert!(aligned.rotation.angle_between(tilt * own) < 1e-3);
    assert_near(aligned.translation, on_slope + normal * 0.5);

    aim(&mut app, Vec3::new(-2.0, 0.0, 2.0));
    let back = at(&app, dragged);
    assert!(back.rotation.angle_between(own) < 1e-3);
    assert_near(back.translation, Vec3::new(-2.0, 0.5, 2.0));
}

#[test]
fn an_aligned_entity_below_a_stretched_parent_stands_on_a_slope() {
    let mut app = floor_app();
    let slope = block(&mut app, Vec3::new(2.0, 0.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
    let tilt = Quat::from_rotation_z(0.5) * Quat::from_rotation_x(0.2);
    change(&mut app, slope, |transform| transform.rotation = tilt);
    let parent = Transform::from_xyz(-2.0, 3.0, 0.0).with_scale(Vec3::new(3.0, 1.0, 0.5));
    let parent = app
        .world_mut()
        .spawn((parent, Visibility::Visible, Name::new("Group")))
        .id();
    let dragged = cube(&mut app, Vec3::ZERO);
    app.world_mut().entity_mut(dragged).insert(ChildOf(parent));
    app.update();
    select(&mut app, dragged);
    app.world_mut().resource_mut::<EditorSnapping>().align = true;

    let normal = tilt * Vec3::Y;
    aim(&mut app, Vec3::new(2.0, 0.0, 0.0) + normal * 0.5);
    app.update();
    let place = *app.world().get::<GlobalTransform>(dragged).unwrap();
    let up = place.affine().transform_vector3(Vec3::Y).normalize();
    assert_near(up, normal);
    let lowest = (0..8).map(|corner| {
        let side = |bit: usize| if corner & bit == 0 { -0.5 } else { 0.5 };
        let corner = place.transform_point(Vec3::new(side(1), side(2), side(4)));
        (corner - Vec3::new(2.0, 0.0, 0.0)).dot(normal) - 0.5
    });
    let lowest = lowest.fold(f32::INFINITY, f32::min);
    assert!(lowest.abs() < 3e-3, "{lowest}");
}

#[test]
fn something_on_a_wall_does_not_reach_into_it() {
    let mut app = floor_app();
    block(
        &mut app,
        Vec3::new(0.0, 2.0, -2.0),
        Vec3::new(6.0, 4.0, 1.0),
    );
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 2.0));
    select(&mut app, dragged);
    let on_wall = Vec3::new(1.0, 2.0, -1.5);
    aim(&mut app, on_wall);
    assert_near(at(&app, dragged).translation, on_wall + Vec3::Z * 0.5);
}

#[test]
fn several_entities_keep_their_arrangement_on_a_surface() {
    let mut app = floor_app();
    let low = cube(&mut app, Vec3::new(-3.0, 2.0, 0.0));
    let high = cube(&mut app, Vec3::new(-2.0, 3.0, 1.0));
    let below = cube(&mut app, Vec3::new(0.0, -2.0, 0.0));
    app.world_mut().entity_mut(below).insert(ChildOf(low));
    app.update();
    select_all(&mut app, &[low, high]);
    aim(&mut app, Vec3::new(1.0, 0.0, 1.0));
    let distance = at(&app, low).translation - at(&app, high).translation;
    assert_near(distance, Vec3::new(-1.0, -1.0, -1.0));
    assert_near(at(&app, high).translation, Vec3::new(1.0, 3.5, 1.0));

    app.world_mut().resource_mut::<EditorSnapping>().align = true;
    let slope = Quat::from_rotation_x(0.4);
    let floor = named(&mut app, "Floor");
    app.world_mut()
        .get_mut::<Transform>(floor)
        .unwrap()
        .rotation = slope;
    release_handles(&mut app);
    let before = at(&app, low).translation - at(&app, high).translation;
    aim(&mut app, Vec3::ZERO);
    let after = at(&app, low).translation - at(&app, high).translation;
    assert_near(after, at(&app, high).rotation * before);
    assert_eq!(at(&app, low).rotation, at(&app, high).rotation);
    assert_eq!(at(&app, below).translation, Vec3::new(0.0, -2.0, 0.0));
}

fn named(app: &mut App, name: &str) -> Entity {
    let world = app.world_mut();
    let mut names = world.query::<(Entity, &Name)>();
    let mut names = names.iter(world);
    names.find(|(_, own)| own.as_str() == name).unwrap().0
}

#[test]
fn hidden_entities_are_no_surfaces_and_locked_ones_are() {
    let mut app = floor_app();
    let block = block(&mut app, Vec3::new(2.0, 0.5, 0.0), Vec3::new(2.0, 1.0, 2.0));
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    let on_block = Vec3::new(2.0, 1.0, 0.0);
    app.world_mut().entity_mut(block).insert(InspectorLocked);
    aim(&mut app, on_block);
    assert_near(at(&app, dragged).translation, on_block + Vec3::Y * 0.5);
    app.world_mut().entity_mut(block).insert((
        Visibility::Hidden,
        InheritedVisibility::HIDDEN,
        ViewVisibility::HIDDEN,
    ));
    aim(&mut app, on_block);
    assert!((at(&app, dragged).translation.y - 0.5).abs() < 1e-3);
}

#[test]
fn an_empty_scene_has_the_ground_as_a_surface() {
    let mut app = floor_app();
    let floor = named(&mut app, "Floor");
    app.world_mut().despawn(floor);
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    aim(&mut app, Vec3::new(1.0, 0.0, 2.0));
    assert_near(at(&app, dragged).translation, Vec3::new(1.0, 0.5, 2.0));
}

#[test]
fn snapping_to_the_grid_and_to_a_surface_work_together() {
    let mut app = floor_app();
    let mut snapping = app.world_mut().resource_mut::<EditorSnapping>();
    (snapping.enabled, snapping.move_step) = (true, 0.5);
    let slope = block(&mut app, Vec3::new(2.0, 0.0, 0.0), Vec3::new(4.0, 1.0, 4.0));
    let tilt = Quat::from_rotation_z(0.3);
    change(&mut app, slope, |transform| transform.rotation = tilt);
    let dragged = cube(&mut app, Vec3::new(-2.0, 3.0, 0.0));
    select(&mut app, dragged);
    aim(&mut app, Vec3::new(-1.1, 0.0, 1.2));
    assert_near(at(&app, dragged).translation, Vec3::new(-1.0, 0.5, 1.0));

    let on_slope = Vec3::new(2.0, 0.0, 0.0) + tilt * Vec3::new(0.2, 0.5, 0.1);
    aim(&mut app, on_slope);
    let place = at(&app, dragged).translation;
    assert_eq!((place.x, place.z), (2.0, 0.0));
    assert!(
        (place.y - (0.5 + 0.5 / bevy_math::ops::cos(0.3))).abs() < 2e-3,
        "{place}"
    );
}

#[test]
fn escape_brings_everything_back_until_the_button_is_released() {
    for surface in [true, false] {
        let mut app = floor_app();
        app.world_mut().resource_mut::<EditorSnapping>().surface = surface;
        let other = cube(&mut app, Vec3::new(-3.0, 2.0, 0.0));
        let primary = cube(&mut app, Vec3::new(-2.0, 3.0, 1.0));
        select_all(&mut app, &[other, primary]);
        let before = [at(&app, other), at(&app, primary)];
        aim(&mut app, Vec3::new(1.0, 0.0, 1.0));
        assert_ne!([at(&app, other), at(&app, primary)], before);
        let window = single::<With<PrimaryWindow>>(&mut app);
        app.world_mut().write_message(KeyboardInput {
            key_code: KeyCode::Escape,
            logical_key: Key::Escape,
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
            timestamp: Duration::ZERO,
        });
        aim(&mut app, Vec3::new(1.5, 0.0, 1.0));
        assert_eq!([at(&app, other), at(&app, primary)], before);
        aim(&mut app, Vec3::new(2.0, 0.0, 1.0));
        release_handles(&mut app);
        assert_eq!([at(&app, other), at(&app, primary)], before);
        aim(&mut app, Vec3::new(1.0, 0.0, 1.0));
        assert_ne!([at(&app, other), at(&app, primary)], before);
    }
}

#[test]
fn a_drag_with_the_pointer_puts_an_entity_on_a_block() {
    let mut app = floor_app();
    block(&mut app, Vec3::new(2.0, 0.5, 0.0), Vec3::new(2.0, 1.0, 2.0));
    let dragged = cube(&mut app, Vec3::new(-2.0, 0.5, 0.0));
    select(&mut app, dragged);
    let from = screen(&mut app, Vec3::new(-2.0, 0.5, 0.0));
    let to = screen(&mut app, Vec3::new(2.0, 1.0, 0.0));
    point(&mut app, from, MOVE);
    app.update();
    press(&mut app, from, PointerButton::Primary);
    for step in [0.3, 0.6, 1.0] {
        point(&mut app, from.lerp(to, step), MOVE);
    }
    app.update();
    assert_near(at(&app, dragged).translation, Vec3::new(2.0, 1.5, 0.0));
    hold_key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    assert_near(at(&app, dragged).translation, Vec3::new(-2.0, 0.5, 0.0));
    release(&mut app, to, PointerButton::Primary);
    assert_eq!(selected(&app), Some(dragged));
}
