use bevy_camera::{Camera, CameraProjection};
use bevy_math::Rect;
use bevy_transform::components::GlobalTransform;

use super::*;
use crate::viewport::box_select::BoxNode;

fn screen(app: &mut App, at: Vec3) -> Vec2 {
    let camera = viewport_camera(app);
    let world = app.world();
    let transform = world.get::<GlobalTransform>(camera).unwrap();
    let camera = world.get::<Camera>(camera).unwrap();
    camera.world_to_viewport(transform, at).unwrap()
}

pub(crate) fn drag_box(app: &mut App, from: Vec2, to: Vec2) {
    point(app, from, MOVE);
    press(app, from, PointerButton::Primary);
    point(app, (from + to) / 2.0, MOVE);
    point(app, to, MOVE);
    release(app, to, PointerButton::Primary);
    app.update();
}

fn boxes(app: &mut App) -> usize {
    count::<(With<ChildOf>, With<BoxNode>)>(app)
}

pub(crate) fn hold_key(app: &mut App, key_code: KeyCode, state: ButtonState) {
    let window = single::<With<PrimaryWindow>>(app);
    app.world_mut().write_message(KeyboardInput {
        key_code,
        logical_key: Key::Unidentified(bevy_input::keyboard::NativeKey::Unidentified),
        state,
        text: None,
        repeat: false,
        window,
        timestamp: Duration::ZERO,
    });
    app.update();
}

#[test]
fn a_box_selects_what_it_touches() {
    let mut app = viewport_app();
    let left = cube(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    let right = cube(&mut app, Vec3::new(1.5, 0.0, 0.0));
    let behind = cube(&mut app, Vec3::new(0.0, 0.0, 9.0));
    let around = cube(&mut app, Vec3::new(1.5, 0.0, 5.0));
    let outside = cube(&mut app, Vec3::new(4.0, 0.0, 0.0));
    let edge = Vec2::new(200.0, 20.0);

    drag_box(&mut app, edge, Vec2::new(2.0, 290.0));
    assert_eq!(all_selected(&app), [left]);
    drag_box(&mut app, Vec2::new(2.0, 2.0), Vec2::new(398.0, 298.0));
    let selected = all_selected(&app);
    assert!(selected.contains(&left) && selected.contains(&right));
    assert!(!selected.contains(&behind));
    assert!(!selected.contains(&around));
    assert!(!selected.contains(&outside));
    assert_eq!(boxes(&mut app), 0);

    drag_box(&mut app, Vec2::new(195.0, 2.0), Vec2::new(205.0, 20.0));
    assert_eq!(all_selected(&app), []);
}

#[test]
fn a_box_selects_what_is_partly_outside_of_the_view() {
    let mut app = viewport_app();
    let around = cube(&mut app, Vec3::ZERO);
    let long = Transform::from_xyz(1.0, 0.0, 0.0).with_scale(Vec3::new(1.0, 1.0, 40.0));
    app.world_mut().entity_mut(around).insert(long);
    let beside = cube(&mut app, Vec3::new(-2.7, 0.0, 0.0));
    app.update();
    let from = Vec2::new(2.0, 2.0);
    drag_box(&mut app, from, Vec2::new(20.0, 290.0));
    assert_eq!(all_selected(&app), [beside]);
    drag_box(&mut app, from, Vec2::new(190.0, 40.0));
    assert_eq!(all_selected(&app), []);
    drag_box(&mut app, Vec2::new(150.0, 2.0), Vec2::new(396.0, 40.0));
    assert_eq!(all_selected(&app), [around]);
}

#[test]
fn a_box_past_the_edge_of_the_view_ends_there() {
    let mut app = viewport_app();
    let cube = cube(&mut app, Vec3::ZERO);
    drag_box(&mut app, Vec2::new(10.0, 10.0), Vec2::new(900.0, -400.0));
    assert_eq!(all_selected(&app), []);
    drag_box(&mut app, Vec2::new(10.0, 10.0), Vec2::new(900.0, 700.0));
    assert_eq!(all_selected(&app), [cube]);
}

#[test]
fn a_click_and_a_box_with_a_modifier_key_add_to_the_selection() {
    let mut app = viewport_app();
    let left = cube(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    let right = cube(&mut app, Vec3::new(1.5, 0.0, 0.0));
    let empty = app
        .world_mut()
        .spawn(Transform::from_xyz(0.0, 9.0, 0.0))
        .id();
    let (on_left, on_right) = (
        screen(&mut app, Vec3::new(-1.5, 0.0, 0.5)),
        screen(&mut app, Vec3::new(1.5, 0.0, 0.5)),
    );
    for key in [KeyCode::ControlLeft, KeyCode::ShiftRight] {
        select(&mut app, empty);
        hold_key(&mut app, key, ButtonState::Pressed);
        click(&mut app, on_left);
        assert_eq!(all_selected(&app), [empty, left]);
        click(&mut app, on_right);
        assert_eq!(all_selected(&app), [empty, left, right]);
        click(&mut app, on_left);
        assert_eq!(all_selected(&app), [empty, right]);
        click(&mut app, Vec2::new(5.0, 5.0));
        assert_eq!(all_selected(&app), [empty, right]);
        drag_box(&mut app, Vec2::new(2.0, 2.0), Vec2::new(190.0, 298.0));
        assert_eq!(all_selected(&app), [empty, right, left]);
        drag_box(&mut app, Vec2::new(195.0, 2.0), Vec2::new(205.0, 20.0));
        assert_eq!(all_selected(&app), [empty, right, left]);
        hold_key(&mut app, key, ButtonState::Released);
    }
}

#[test]
fn a_box_is_drawn_until_it_is_dropped_or_canceled() {
    let mut app = viewport_app();
    let left = cube(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    select(&mut app, left);
    let from = Vec2::new(10.0, 10.0);
    point(&mut app, from, MOVE);
    press(&mut app, from, PointerButton::Primary);
    point(&mut app, from + 2.0, MOVE);
    assert_eq!(boxes(&mut app), 0);
    point(&mut app, Vec2::new(200.0, 100.0), MOVE);
    assert_eq!(boxes(&mut app), 1);
    hold_key(&mut app, KeyCode::Escape, ButtonState::Pressed);
    assert_eq!(boxes(&mut app), 0);
    release(&mut app, Vec2::new(200.0, 100.0), PointerButton::Primary);
    assert_eq!(all_selected(&app), [left]);

    press(&mut app, from, PointerButton::Primary);
    point(&mut app, Vec2::new(20.0, 100.0), MOVE);
    assert_eq!(boxes(&mut app), 1);
    set_mode(&mut app, InspectorMode::Preview);
    assert_eq!(boxes(&mut app), 0);
}

#[test]
fn a_drag_on_a_handle_draws_no_box() {
    let mut app = viewport_app();
    let empty = app.world_mut().spawn(Transform::default()).id();
    let other = cube(&mut app, Vec3::new(0.0, 1.5, 0.0));
    select(&mut app, empty);
    let handle = screen(&mut app, Vec3::Y * 0.4);
    point(&mut app, handle, MOVE);
    app.update();
    press(&mut app, handle, PointerButton::Primary);
    point(&mut app, handle - Vec2::new(0.0, 60.0), MOVE);
    assert_eq!(boxes(&mut app), 0);
    release(
        &mut app,
        handle - Vec2::new(0.0, 60.0),
        PointerButton::Primary,
    );
    assert_eq!(all_selected(&app), [empty]);
    assert!(app.world().get::<Transform>(empty).unwrap().translation.y > 0.1);

    app.world_mut().run_operation::<SelectTool>().unwrap();
    app.update();
    assert!(handles(&mut app).is_none());
    drag_box(&mut app, Vec2::new(100.0, 2.0), Vec2::new(300.0, 80.0));
    assert_eq!(all_selected(&app), [other]);
}

#[test]
fn what_is_near_the_camera_is_cut_off_before_it_is_compared() {
    let projection = bevy_camera::PerspectiveProjection {
        aspect_ratio: SIZE.x as f32 / SIZE.y as f32,
        ..Default::default()
    };
    let is_in = |min: Vec3, max: Vec3, area: Rect| {
        bounds::is_in_area(
            bounds::corners(&Aabb::from_min_max(min, max), &GlobalTransform::IDENTITY),
            projection.get_clip_from_view(),
            Some(projection.near),
            SIZE.as_vec2(),
            area,
        )
    };
    let all = Rect::from_corners(Vec2::ZERO, SIZE.as_vec2());
    let left = Rect::from_corners(Vec2::ZERO, Vec2::new(190.0, 300.0));
    assert!(is_in(Vec3::splat(-10.0), Vec3::splat(10.0), all));
    assert!(is_in(
        Vec3::new(1.0, -1.0, -50.0),
        Vec3::new(2.0, 1.0, 50.0),
        all
    ));
    assert!(!is_in(
        Vec3::new(1.0, -1.0, -50.0),
        Vec3::new(2.0, 1.0, 50.0),
        left
    ));
    assert!(!is_in(
        Vec3::new(-1.0, -1.0, 1.0),
        Vec3::new(1.0, 1.0, 50.0),
        all
    ));
    assert!(!is_in(Vec3::NAN, Vec3::NAN, all));

    let corner = Rect::from_corners(Vec2::new(300.0, 0.0), Vec2::new(310.0, 10.0));
    let turned = GlobalTransform::from(Transform::from_xyz(0.0, 0.0, -10.0).with_rotation(
        bevy_math::Quat::from_rotation_z(core::f32::consts::FRAC_PI_4),
    ));
    let box_of = Aabb::from_min_max(Vec3::splat(-3.0), Vec3::splat(3.0));
    assert!(!bounds::is_in_area(
        bounds::corners(&box_of, &turned),
        projection.get_clip_from_view(),
        Some(projection.near),
        SIZE.as_vec2(),
        corner,
    ));
}

#[test]
fn the_view_frames_things_of_any_size() {
    let mut app = viewport_app();
    let subject = cube(&mut app, Vec3::new(3.0, 2.0, 1.0));
    let framed = |app: &mut App, scale: f32| {
        app.world_mut().get_mut::<Transform>(subject).unwrap().scale = Vec3::splat(scale);
        app.update();
        app.update();
        app.world_mut().run_operation::<FrameSelection>().unwrap();
        app.update();
        app.update();
        let camera = viewport_camera(app);
        let Projection::Perspective(projection) = app.world().get::<Projection>(camera).unwrap()
        else {
            panic!()
        };
        let (near, far) = (projection.near, projection.far);
        let at = app.world().get::<Transform>(camera).unwrap().translation;
        let distance = at.distance(Vec3::new(3.0, 2.0, 1.0));
        let radius = scale * 3.0_f32.sqrt() / 2.0;
        assert!(distance - radius > near, "{distance} {near}");
        assert!(distance + radius < far, "{distance} {far}");
        let top = screen(app, Vec3::new(3.0, 2.0 + radius, 1.0)).y;
        assert!(top > 0.0 && top <= CENTER.y, "{top}");
        top
    };
    select(&mut app, subject);
    for scale in [1.0, 30.0, 40_000.0, 0.01] {
        assert!(framed(&mut app, scale) < 40.0);
    }
    framed(&mut app, 1e-5);

    let empty = app
        .world_mut()
        .spawn(Transform::from_xyz(-20.0, 0.0, 0.0))
        .id();
    select(&mut app, empty);
    app.world_mut().run_operation::<FrameSelection>().unwrap();
    app.update();
    let camera = viewport_camera(&mut app);
    let at = app.world().get::<Transform>(camera).unwrap().translation;
    let distance = at.distance(Vec3::new(-20.0, 0.0, 0.0));
    assert!((2.0..5.0).contains(&distance), "{distance}");
}

#[test]
fn the_view_frames_the_whole_selection_or_the_whole_scene() {
    let mut app = viewport_app();
    assert!(app.world_mut().run_operation::<FrameSelection>().is_err());
    let left = cube(&mut app, Vec3::new(-10.0, 0.0, 0.0));
    let right = cube(&mut app, Vec3::new(4.0, 0.0, 0.0));
    let light = app
        .world_mut()
        .spawn(Transform::from_xyz(30.0, 0.0, 0.0))
        .id();
    app.update();
    let frame = |app: &mut App| {
        app.world_mut().run_operation::<FrameSelection>().unwrap();
        app.update();
        let camera = viewport_camera(app);
        app.world().get::<Transform>(camera).unwrap().translation.x
    };
    assert!((frame(&mut app) + 3.0).abs() < 1e-3);
    select_all(&mut app, &[left, light]);
    let middle = (-10.5 + 30.0 + 1.0 / 3.0_f32.sqrt()) / 2.0;
    assert!((frame(&mut app) - middle).abs() < 1e-3);
    select_all(&mut app, &[left, right]);
    press_key(&mut app, 'f');
    app.update();
    let camera = viewport_camera(&mut app);
    let at = app.world().get::<Transform>(camera).unwrap().translation;
    assert!((at.x + 3.0).abs() < 1e-3);
}
