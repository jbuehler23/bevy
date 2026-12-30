use super::*;
use crate::details_panel::{
    rotation::{angles_of, same_angles, shown_angle, write_angles},
    types::FieldType,
    write_field, FieldMark, InspectorAngle,
};
use bevy_math::{DQuat, DVec3, EulerRot, Quat};

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Turned {
    rotation: Quat,
    #[reflect(@ReadOnly)]
    fixed: Quat,
    maybe: Option<f32>,
}

fn angles(rotation: Quat) -> DVec3 {
    let registry = TypeRegistry::new();
    angles_of(&rotation, FieldType::Reflected(&registry)).unwrap()
}

fn shown(rotation: Quat) -> [f64; 3] {
    angles(rotation).to_array().map(shown_angle)
}

fn written(x: f64, y: f64, z: f64) -> Quat {
    let registry = TypeRegistry::new();
    let mut rotation = Quat::IDENTITY;
    write_angles(
        &mut rotation,
        DVec3::new(x, y, z),
        FieldType::Reflected(&registry),
    );
    rotation
}

/// The numbers shown in the inputs of the rotation.
fn inputs(app: &mut App) -> [f64; 3] {
    let mut shown = [f64::NAN; 3];
    let mut inputs = app.world_mut().query::<(&InspectorAngle, &NumericValue)>();
    for (axis, value) in inputs.iter(app.world()) {
        shown[axis.0] = value.as_f64();
    }
    shown
}

fn enter(app: &mut App, axis: usize, value: f64) {
    let mut inputs = app.world_mut().query::<(Entity, &InspectorAngle)>();
    let (input, _) = inputs
        .iter(app.world())
        .find(|(_, angle)| angle.0 == axis)
        .unwrap();
    trigger_change(app, input, value);
    settle(app);
}

fn turned_app(rotation: Quat) -> (App, Entity) {
    let mut app = test_app();
    app.register_type::<Turned>();
    app.insert_resource(InspectorSources::local());
    let entity = inspect(
        &mut app,
        Turned {
            rotation,
            ..Default::default()
        },
    );
    (app, entity)
}

fn rotation_of(app: &App, entity: Entity) -> Quat {
    app.world().get::<Turned>(entity).unwrap().rotation
}

#[test]
fn angles_survive_being_stored_in_a_quaternion() {
    for x in [-90.0, -89.5, -45.0, 0.0, 12.3456, 45.0, 90.0] {
        for y in [-179.0, -90.0, 0.0, 33.3, 45.0, 135.0, 180.0] {
            for z in [-120.5, 0.0, 45.0, 90.0, 180.0] {
                let rotation = written(x, y, z);
                let expected = DVec3::new(x, y, z);
                assert!(same_angles(angles(rotation), expected), "{expected}");
                if x.abs() < 89.0 {
                    assert_eq!(shown(rotation), [x, y, z]);
                }
            }
        }
    }
    assert_eq!(shown(written(90.0, 0.0, 0.0)), [90.0, 0.0, 0.0]);
    assert_eq!(shown(written(-90.0, 30.0, 0.0)), [-90.0, 30.0, 0.0]);
    assert_eq!(
        shown(Quat::from_xyzw(0.0, 1.0, 0.0, -0.0)),
        [0.0, 180.0, 0.0]
    );
}

#[test]
fn angles_are_applied_in_the_documented_order() {
    let [x, y, z] = [20.0_f32, 50.0, -70.0].map(f32::to_radians);
    let expected = Quat::from_euler(EulerRot::YXZ, y, x, z);
    assert!(written(20.0, 50.0, -70.0).angle_between(expected) < 1e-3);
    assert_eq!(shown(expected), [20.0, 50.0, -70.0]);
}

#[test]
fn a_quaternion_that_is_no_rotation_can_be_shown_and_edited() {
    let registry = TypeRegistry::new();
    let ty = FieldType::Reflected(&registry);
    let broken = [
        Quat::from_xyzw(0.0, 0.0, 0.0, 0.0),
        Quat::from_xyzw(f32::NAN, 0.0, 0.0, 1.0),
        Quat::from_xyzw(f32::INFINITY, 0.0, 0.0, 1.0),
    ];
    for mut rotation in broken {
        assert_eq!(shown(rotation), [0.0; 3]);
        write_angles(&mut rotation, DVec3::new(0.0, 45.0, 0.0), ty);
        assert_eq!(shown(rotation), [0.0, 45.0, 0.0]);
    }
    let long = Quat::from_xyzw(0.0, 3.0, 0.0, 3.0);
    assert_eq!(shown(long), [0.0, 90.0, 0.0]);
    let mut kept = long;
    write_angles(&mut kept, DVec3::new(0.0, 90.0, 0.0), ty);
    assert_eq!(kept, long);
}

#[test]
fn a_rotation_is_one_row_with_three_angles() {
    let (mut app, _) = turned_app(Quat::from_rotation_y(core::f32::consts::FRAC_PI_4));
    assert_eq!(inputs(&mut app), [0.0, 45.0, 0.0]);
    let index = app.world().resource::<DetailsIndex>();
    let row = index.widget(Turned::type_path(), "rotation").unwrap();
    for name in ["X", "Y", "Z"] {
        assert!(has_text(app.world(), row, name));
    }
    assert!(!has_text(app.world(), row, "W"));
    assert!(widget_at(&app, "rotation.x").is_none());
    let entries = field_entries(&Turned::default(), &TypeRegistry::new());
    let fixed = FieldValue::Label("0, 0, 0 degrees".into());
    assert_eq!(entry(&entries, "fixed").value, fixed);
    assert_eq!(entry(&entries, "rotation").mark, FieldMark::None);
}

#[test]
fn entering_one_angle_leaves_the_others() {
    let (mut app, entity) = turned_app(written(10.0, 20.0, 30.0));
    for (axis, value) in [(0, 95.0), (0, 90.0), (1, 450.0), (2, -200.0), (0, 170.0)] {
        let mut expected = inputs(&mut app);
        expected[axis] = value;
        enter(&mut app, axis, value);
        assert_eq!(inputs(&mut app), expected);
        let [x, y, z] = expected;
        let stored = rotation_of(&app, entity);
        assert!(stored.angle_between(written(x, y, z)) < 1e-3);
        assert!(stored.is_normalized());
    }
}

#[test]
fn entered_angles_are_kept_when_the_rows_are_spawned_again() {
    let (mut app, entity) = turned_app(Quat::IDENTITY);
    enter(&mut app, 1, 450.0);
    app.world_mut().get_mut::<Turned>(entity).unwrap().maybe = Some(1.0);
    settle(&mut app);
    assert!(widget_at(&app, "maybe.0").is_some());
    assert_eq!(inputs(&mut app), [0.0, 450.0, 0.0]);
}

#[test]
fn entered_angles_are_dropped_when_the_rotation_changes_elsewhere() {
    let (mut app, entity) = turned_app(Quat::IDENTITY);
    enter(&mut app, 1, 450.0);
    app.world_mut().get_mut::<Turned>(entity).unwrap().rotation = written(0.0, 91.0, 0.0);
    settle(&mut app);
    assert_eq!(inputs(&mut app), [0.0, 91.0, 0.0]);

    enter(&mut app, 1, 450.0);
    let other = Turned {
        rotation: written(0.0, 90.0, 0.0),
        ..Default::default()
    };
    let other = app.world_mut().spawn(other).id();
    let other = InspectableEntity::new(other, InspectorSource::Local);
    select(&mut app, Some(other));
    assert_eq!(inputs(&mut app), [0.0, 90.0, 0.0]);
}

#[test]
fn leaving_an_angle_as_it_is_shown_does_not_change_the_rotation() {
    let rotation = Quat::from_xyzw(0.1, 0.7, -0.3, 0.6).normalize();
    let (mut app, entity) = turned_app(rotation);
    for axis in 0..3 {
        let value = inputs(&mut app)[axis];
        enter(&mut app, axis, value);
    }
    assert_eq!(rotation_of(&app, entity), rotation);
}

#[test]
fn a_part_of_a_read_only_rotation_is_not_written() {
    let registry = TypeRegistry::new();
    let mut turned = Turned::default();
    let one = float(1.0);
    assert!(!write_field(&mut turned, "fixed.x", &one, &registry, None));
    assert!(write_field(
        &mut turned,
        "rotation.x",
        &one,
        &registry,
        None
    ));
    assert_eq!((turned.fixed.x, turned.rotation.x), (0.0, 1.0));
}

#[test]
fn a_double_precision_rotation_has_angles_too() {
    let registry = TypeRegistry::new();
    let mut rotation = DQuat::IDENTITY;
    let angles = FieldValue::Rotation(DVec3::new(0.0, 0.0, 60.0));
    assert!(write_field(&mut rotation, "", &angles, &registry, None));
    let entries = field_entries(&rotation, &registry);
    let FieldValue::Rotation(angles) = entry(&entries, "").value else {
        panic!("{entries:?}");
    };
    assert!(angles.abs_diff_eq(DVec3::new(0.0, 0.0, 60.0), 1e-9));
}

#[test]
fn a_quaternion_of_zeros_can_be_set_to_no_rotation() {
    let registry = TypeRegistry::new();
    let mut rotation = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0);
    write_angles(&mut rotation, DVec3::ZERO, FieldType::Reflected(&registry));
    assert_eq!(rotation, Quat::IDENTITY);
}
