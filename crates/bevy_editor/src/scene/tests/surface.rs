use bevy_camera::{
    primitives::Aabb,
    visibility::{InheritedVisibility, ViewVisibility, Visibility},
};
use bevy_inspector::InspectorLocked;
use bevy_math::Quat;
use bevy_operations::{
    args::OperationArgs,
    operation::{Operation, OperationOutcome},
};
use bevy_ui::{widget::Text, Display, Node};

use super::{
    operations::{of, run, steps, undo},
    several::{named, open_room, room_app},
    *,
};
use crate::{
    scene::notice::NoticeText,
    viewport::tests::{all_selected, select_all},
    EditorSnapping,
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
