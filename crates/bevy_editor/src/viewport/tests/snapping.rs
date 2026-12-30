use core::f32::consts::FRAC_PI_4;

use bevy_dev_tools::infinite_grid::InfiniteGridSettings;
use bevy_feathers::display::SvgIcon;
use bevy_gizmos::transform_gizmo::TransformGizmoSpace;
use bevy_math::Quat;
use bevy_operations::{
    operation::OperationOutcome, palette::OperationPalette, registry::Operations, ui::RunOperation,
};
use bevy_ui::Checked;

use super::{selection::hold_key, *};
use crate::viewport::tools::{space_icon, steps_text, SpaceIcon};

fn snapping_app(change: impl FnOnce(&mut EditorSnapping)) -> App {
    let mut app = viewport_app();
    let mut snapping = app.world_mut().resource_mut::<EditorSnapping>();
    snapping.enabled = true;
    change(&mut snapping);
    app
}

fn transform(app: &App, entity: Entity) -> Transform {
    *app.world().get::<Transform>(entity).unwrap()
}

fn spawn(app: &mut App, transform: Transform) -> Entity {
    app.world_mut().spawn(transform).id()
}

fn move_by(app: &mut App, axis: TransformGizmoAxis, by: Vec3) {
    hold_handles(app, axis, |at| at.translation += by);
    release_handles(app);
}

#[test]
fn the_primary_entity_lands_on_the_grid_and_the_others_keep_their_distance() {
    for step in EditorSnapping::MOVE_STEPS {
        let mut app = snapping_app(|snapping| snapping.move_step = step);
        let other = spawn(&mut app, Transform::from_xyz(1.03, 0.2, -4.0));
        let primary = spawn(&mut app, Transform::from_xyz(-0.13, 0.37, 0.0));
        select_all(&mut app, &[other, primary]);
        move_by(&mut app, TransformGizmoAxis::X, Vec3::X * -7.21);
        let expected = ((-7.34_f64 / f64::from(step)).round() * f64::from(step)) as f32;
        let at = transform(&app, primary).translation;
        assert!((at.x - expected).abs() < 1e-5, "{at} {expected}");
        assert_eq!((at.y, at.z), (0.37, 0.0));
        let other_at = transform(&app, other).translation;
        assert!((other_at - at).abs_diff_eq(Vec3::new(1.16, -0.17, -4.0), 1e-4));
        assert_eq!((other_at.y, other_at.z), (0.2, -4.0));

        move_by(
            &mut app,
            TransformGizmoAxis::View,
            Vec3::new(3.3, -2.2, 1.1),
        );
        let at = transform(&app, primary).translation;
        let off = (at / step - (at / step).round()).abs().max_element();
        assert!(off < 1e-3, "{at} is not a multiple of {step}");
    }
}

#[test]
fn snapped_numbers_are_short() {
    let mut app = snapping_app(|snapping| snapping.move_step = 0.1);
    let primary = spawn(&mut app, Transform::from_xyz(0.1234, 0.0, 0.0));
    select(&mut app, primary);
    move_by(&mut app, TransformGizmoAxis::X, Vec3::X * 0.2);
    assert_eq!(transform(&app, primary).translation.x, 0.3);
    move_by(&mut app, TransformGizmoAxis::X, Vec3::X * -0.62);
    assert_eq!(transform(&app, primary).translation.x, -0.3);
}

#[test]
fn what_turns_in_steps_around_another_entity_gets_short_numbers() {
    let mut app = snapping_app(|_| {});
    let other = spawn(&mut app, Transform::from_xyz(-11.0, 0.0, 0.0));
    let primary = spawn(&mut app, Transform::from_xyz(-5.0, 0.0, 0.0));
    select_all(&mut app, &[other, primary]);
    app.world_mut().run_operation::<RotateTool>().unwrap();
    app.update();
    hold_handles(&mut app, TransformGizmoAxis::Y, |at| {
        at.rotation = Quat::from_rotation_y(-core::f32::consts::FRAC_PI_2);
    });
    release_handles(&mut app);
    let at = transform(&app, other).translation;
    assert_eq!(at, Vec3::new(-5.0, 0.0, -6.0));
}

#[test]
fn a_press_on_the_handles_moves_nothing_to_the_grid() {
    let mut app = snapping_app(|_| {});
    let primary = spawn(&mut app, Transform::from_xyz(0.13, 0.0, 0.0));
    select(&mut app, primary);
    move_by(&mut app, TransformGizmoAxis::X, Vec3::ZERO);
    assert_eq!(transform(&app, primary).translation.x, 0.13);
}

#[test]
fn ctrl_turns_snapping_the_other_way_round() {
    let mut app = snapping_app(|_| {});
    let primary = spawn(&mut app, Transform::default());
    select(&mut app, primary);
    let moved = |app: &mut App| {
        hold_handles(app, TransformGizmoAxis::X, |at| at.translation.x += 0.4);
        let x = transform(app, primary).translation.x;
        hold_handles(app, TransformGizmoAxis::X, |_| {});
        release_handles(app);
        x
    };
    assert_eq!(moved(&mut app), 0.5);
    hold_key(&mut app, KeyCode::ControlLeft, ButtonState::Pressed);
    assert_eq!(moved(&mut app), 0.4);
    app.world_mut().run_operation::<ToggleSnapping>().unwrap();
    assert_eq!(moved(&mut app), 0.5);
    hold_key(&mut app, KeyCode::ControlLeft, ButtonState::Released);
    assert_eq!(moved(&mut app), 0.4);
}

#[test]
fn local_moves_go_in_steps_along_the_axes_of_the_primary_entity() {
    let mut app = snapping_app(|_| {});
    let turn = Quat::from_rotation_y(FRAC_PI_4);
    let start = Vec3::new(0.13, 0.0, 0.0);
    let primary = spawn(
        &mut app,
        Transform::from_translation(start).with_rotation(turn),
    );
    select(&mut app, primary);
    let args = SetTransformSpace::args(TransformGizmoSpace::Local);
    let outcome = app
        .world_mut()
        .run_operation_with::<SetTransformSpace>(args);
    assert_eq!(outcome.unwrap(), OperationOutcome::Finished);
    app.update();
    move_by(&mut app, TransformGizmoAxis::X, turn * Vec3::X * 1.2);
    let at = transform(&app, primary).translation;
    assert!(at.abs_diff_eq(start + turn * Vec3::X, 1e-4), "{at}");
}

#[test]
fn rotations_and_scales_go_in_steps() {
    let mut app = snapping_app(|_| {});
    let other = spawn(
        &mut app,
        Transform::from_xyz(2.0, 0.0, 0.0).with_scale(Vec3::splat(2.0)),
    );
    let start = Transform::from_scale(Vec3::new(1.0, 2.0, 0.5));
    let primary = spawn(&mut app, start);
    select_all(&mut app, &[other, primary]);
    let settings = |app: &App| app.world().resource::<TransformGizmoSettings>().snap_rotate;
    for step in EditorSnapping::TURN_STEPS {
        let args = SetTurnStep::args(step);
        app.world_mut()
            .run_operation_with::<SetTurnStep>(args)
            .unwrap();
        app.update();
        assert_eq!(settings(&app), Some(step.to_radians()));
    }
    app.world_mut().run_operation::<ScaleTool>().unwrap();
    app.update();
    for (step, expected) in [(0.1, 1.3), (0.25, 1.25), (0.5, 1.5)] {
        let args = SetScaleStep::args(step);
        app.world_mut()
            .run_operation_with::<SetScaleStep>(args)
            .unwrap();
        hold_handles(&mut app, TransformGizmoAxis::X, |at| at.scale.x = 1.32);
        let scale = transform(&app, primary).scale;
        assert_eq!(scale, Vec3::new(expected, 2.0, 0.5));
        assert_eq!(
            transform(&app, other).scale,
            Vec3::new(2.0 * expected, 2.0, 2.0)
        );
        hold_handles(&mut app, TransformGizmoAxis::X, |_| {});
        release_handles(&mut app);
        assert_eq!(transform(&app, primary), start);
    }
    hold_handles(&mut app, TransformGizmoAxis::View, |at| at.scale *= 1.6);
    release_handles(&mut app);
    assert_eq!(transform(&app, primary).scale, Vec3::new(1.5, 3.0, 0.75));
    assert_eq!(transform(&app, other).translation, Vec3::X * 3.0);
}

#[test]
fn a_step_has_to_be_a_distance() {
    let mut app = snapping_app(|_| {});
    for step in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        let outcome = app
            .world_mut()
            .run_operation_with::<SetMoveStep>(SetMoveStep::args(step))
            .unwrap();
        assert_eq!(outcome, OperationOutcome::Canceled);
    }
    assert_eq!(app.world().resource::<EditorSnapping>().move_step, 0.5);
    app.world_mut().resource_mut::<EditorSnapping>().move_step = 0.0;
    let primary = spawn(&mut app, Transform::default());
    select(&mut app, primary);
    move_by(&mut app, TransformGizmoAxis::X, Vec3::X * 0.3);
    assert_eq!(transform(&app, primary).translation.x, 0.3);
}

#[test]
fn the_grid_shows_the_step_where_it_can_be_read() {
    let mut app = snapping_app(|snapping| snapping.move_step = 0.25);
    let camera = viewport_camera(&mut app);
    let cell = |app: &mut App, height: f32| {
        app.world_mut()
            .get_mut::<Transform>(camera)
            .unwrap()
            .translation
            .y = height;
        app.update();
        app.update();
        let grid = single::<With<InfiniteGridSettings>>(app);
        1.0 / app.world().get::<InfiniteGridSettings>(grid).unwrap().scale
    };
    assert_eq!(cell(&mut app, 3.0), 0.25);
    assert_eq!(cell(&mut app, 0.0), 0.25);
    assert_eq!(cell(&mut app, 60.0), 2.5);
    assert_eq!(cell(&mut app, -300.0), 25.0);
}

#[test]
fn the_grid_has_cells_of_a_chosen_size_and_ends_at_the_chosen_distance() {
    let mut app = snapping_app(|snapping| snapping.move_step = 0.25);
    let look = |app: &mut App| {
        app.update();
        let grid = single::<With<InfiniteGridSettings>>(app);
        let grid = app.world().get::<InfiniteGridSettings>(grid).unwrap();
        (1.0 / grid.scale, grid.fadeout_distance)
    };
    assert_eq!(look(&mut app), (0.25, 100.0));
    let set_cell = |app: &mut App, size| {
        let world = app.world_mut();
        world.run_operation_with::<SetGridCell>(SetGridCell::args(size))
    };
    set_cell(&mut app, Some(0.5)).unwrap();
    app.world_mut()
        .run_operation_with::<SetGridDistance>(SetGridDistance::args(300.0))
        .unwrap();
    assert_eq!(look(&mut app), (0.5, 300.0));

    for size in [0.0, -1.0, f32::NAN] {
        let outcome = set_cell(&mut app, Some(size)).unwrap();
        assert_eq!(outcome, OperationOutcome::Canceled);
    }
    assert_eq!(look(&mut app), (0.5, 300.0));
    set_cell(&mut app, None).unwrap();
    assert_eq!(look(&mut app), (0.25, 300.0));

    app.insert_resource(EditorGrid {
        follows_step: false,
        cell: f32::INFINITY,
        distance: 0.0,
        ..Default::default()
    });
    assert_eq!(look(&mut app), (1.0, 100.0));
}

#[test]
fn every_tool_is_an_operation_in_the_palette() {
    let mut app = viewport_app();
    let world = app.world_mut();
    let mut buttons = world.query_filtered::<&RunOperation, With<ToolChoice>>();
    let buttons = buttons.iter(world).cloned().collect::<Vec<_>>();
    assert!(buttons.len() > 20);
    let entries = OperationPalette::list(world);
    for button in &buttons {
        let entry = entries
            .iter()
            .find(|entry| entry.operation == button.id && entry.args == button.args);
        assert!(entry.is_some(), "{button:?} is not in the palette");
        world.resource_mut::<EditorOverlays>().shown = true;
        let run = world.run_operation_by_id_with(&button.id, button.args.clone());
        assert_eq!(run.unwrap(), OperationOutcome::Finished);
    }
    let operations = world.resource::<Operations>();
    for button in &buttons {
        assert!(!operations.get(&button.id).unwrap().description().is_empty());
    }
}

#[test]
fn the_menus_of_the_toolbar_show_what_is_chosen() {
    let mut app = viewport_app();
    let world = app.world_mut();
    world
        .run_operation_with::<SetMoveStep>(SetMoveStep::args(2.0))
        .unwrap();
    world
        .run_operation_with::<SetPivot>(SetPivot::args(EditorPivot::Middle))
        .unwrap();
    app.update();
    app.update();
    let chosen = |app: &mut App| {
        let world = app.world_mut();
        let mut items = world.query_filtered::<&ToolChoice, With<Checked>>();
        items.iter(world).copied().collect::<Vec<_>>()
    };
    let shown = chosen(&mut app);
    for choice in [
        ToolChoice::MoveStep(2.0),
        ToolChoice::TurnStep(15.0),
        ToolChoice::Pivot(EditorPivot::Middle),
        ToolChoice::Space(TransformGizmoSpace::World),
    ] {
        assert!(shown.contains(&choice), "{choice:?}");
    }
    let steps = steps_text(app.world().resource::<EditorSnapping>());
    assert!(
        steps.starts_with("Moves by 2 m, rotates by 15 deg"),
        "{steps}"
    );
}

#[test]
fn the_menu_with_the_axes_shows_the_icon_of_those_chosen() {
    let mut app = viewport_app();
    for space in [TransformGizmoSpace::Local, TransformGizmoSpace::World] {
        app.world_mut()
            .run_operation_with::<SetTransformSpace>(SetTransformSpace::args(space))
            .unwrap();
        app.update();
        let shown = single::<With<SpaceIcon>>(&mut app);
        let icon = app.world().get::<SvgIcon>(shown).unwrap();
        assert_eq!(icon.svg.path().unwrap().to_string(), space_icon(space));
    }
}

#[test]
fn a_small_scale_keeps_its_digits() {
    let mut app = snapping_app(|snapping| snapping.scale_step = 0.1);
    let small = Transform::from_scale(Vec3::new(0.00254, 0.0000254, -0.0254));
    let small = spawn(&mut app, small);
    let primary = spawn(&mut app, Transform::IDENTITY);
    select_all(&mut app, &[small, primary]);
    app.world_mut().run_operation::<ScaleTool>().unwrap();
    app.update();
    hold_handles(&mut app, TransformGizmoAxis::View, |at| at.scale *= 1.1);
    release_handles(&mut app);
    assert_eq!(transform(&app, primary).scale, Vec3::splat(1.1));
    let scale = transform(&app, small).scale;
    assert_eq!(scale, Vec3::new(0.002794, 0.00002794, -0.02794));
}

#[cfg(feature = "bevy_settings")]
#[test]
fn the_steps_are_saved_with_the_settings_of_the_editor() {
    use bevy_settings::ReflectSettingsGroup;

    let app = viewport_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let group = registry
        .get(core::any::TypeId::of::<EditorSnapping>())
        .and_then(|registration| registration.data::<ReflectSettingsGroup>())
        .unwrap();
    assert_eq!(group.settings_group_name(), "snapping");
    assert_eq!(group.settings_source(), Some("editor"));
}
