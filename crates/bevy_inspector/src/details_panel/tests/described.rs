use super::*;
use crate::details_panel::{
    described_field_entries, walk::walk_entries, write_described_field, FieldMark, FieldMarkEdit,
    InspectorFieldMark,
};
use crate::details_panel::{shown::Shown, types::FieldType};
use crate::{DetailsGroup, InspectorDetails};
use bevy_annotations::Precision;
use bevy_camera::visibility::Visibility;
use bevy_ecs::component::Components;
use bevy_math::{DQuat, DVec3, Quat, Vec3};
use bevy_reflect::{GetTypeRegistration, PartialReflect, TypePath};
use bevy_remote::schemas::{dynamic::default_dynamic, index::SchemaRegistry, SchemaTypesMetadata};

#[derive(Reflect, Clone, PartialEq, Debug)]
#[reflect(Default, @DisplayName("The whole"))]
struct Whole {
    #[reflect(@ValueRange(0.0..=2.0), @Step(0.5), @Precision(1), @Unit("m"), @DisplayName("Size"))]
    size: f32,
    #[reflect(@ReadOnly)]
    fixed: Part,
    part: Part,
    place: Vec3,
    turn: Quat,
    precise: DQuat,
    #[reflect(@ValueRange(-1.0..=1.0))]
    offset: Vec3,
    wrapped: Meters,
    kind: Kind,
    form: Form,
    maybe: Option<f32>,
    #[reflect(@ValueRange(0.0..=9.0))]
    many: Vec<i32>,
    color: Color,
    letter: char,
    small: u8,
    large: u64,
    text: String,
    on: bool,
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
struct Part {
    count: i64,
    #[reflect(@Unit("s"))]
    time: f64,
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default, @Unit("km"))]
struct Meters(f32);

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
enum Kind {
    #[default]
    One,
    #[reflect(@DisplayName("The second"))]
    Two,
}

#[derive(Reflect, Clone, PartialEq, Debug, Default)]
#[reflect(Default)]
enum Form {
    #[default]
    Empty,
    Round(#[reflect(@Unit("cm"))] f32),
    Square {
        side: f32,
        part: Part,
    },
    Sealed(Bound),
}

#[derive(Reflect, Clone, PartialEq, Debug)]
struct Bound(f32);

impl Default for Whole {
    fn default() -> Self {
        Self {
            size: 1.5,
            fixed: Part::default(),
            part: Part {
                count: -4,
                time: 0.25,
            },
            place: Vec3::new(1.0, 2.0, 3.0),
            turn: Quat::from_rotation_y(0.5),
            precise: DQuat::IDENTITY,
            offset: Vec3::ZERO,
            wrapped: Meters(4.0),
            kind: Kind::One,
            form: Form::Square {
                side: 1.0,
                part: Part::default(),
            },
            maybe: Some(2.0),
            many: vec![1, 2],
            color: Color::srgb(1.0, 0.5, 0.0),
            letter: 'x',
            small: 200,
            large: 7,
            text: "text".into(),
            on: true,
        }
    }
}

fn describe<T: GetTypeRegistration>() -> (TypeRegistry, SchemaRegistry) {
    let mut registry = TypeRegistry::default();
    registry.register::<T>();
    let schemas = SchemaRegistry::from_type_registry(
        &registry,
        &SchemaTypesMetadata::default(),
        &Components::default(),
    );
    (registry, schemas)
}

#[test]
fn a_described_value_has_the_rows_of_the_value_itself() {
    let (registry, schemas) = describe::<Whole>();
    let schema = schemas.get(Whole::type_path()).unwrap();
    let described = described_field_entries(&*default_dynamic(schema), schema);
    let expected = field_entries(&Whole::default(), &registry);
    assert_eq!(described.len(), expected.len());
    for (described, expected) in described.iter().zip(&expected) {
        assert_eq!(described, expected);
    }
    assert!(described.iter().any(|entry| entry.annotations.read_only));
}

#[test]
fn a_described_value_is_written_like_the_value_itself() {
    let (registry, schemas) = describe::<Whole>();
    let schema = schemas.get(Whole::type_path()).unwrap();
    let mut value = default_dynamic(schema);
    let mut expected = Whole::default();
    let number = |number| FieldValue::Number(NumericValue::F32(number));
    let variant = |variants: &[&str], selected| FieldValue::Variant {
        variants: variants.iter().map(ToString::to_string).collect(),
        selected,
    };
    let forms = ["Empty", "Round", "Square", "Sealed"];
    let edits = [
        ("size", number(9.0), true),
        (
            "fixed.count",
            FieldValue::Number(NumericValue::I64(3)),
            false,
        ),
        (
            "part.count",
            FieldValue::Number(NumericValue::I64(i64::MIN)),
            true,
        ),
        ("place.y", number(0.1), true),
        (
            "turn",
            FieldValue::Rotation(DVec3::new(10.0, 450.0, -200.0)),
            true,
        ),
        ("turn", FieldValue::Rotation(DVec3::NAN), false),
        ("place", FieldValue::Rotation(DVec3::ZERO), false),
        (
            "precise",
            FieldValue::Rotation(DVec3::new(90.0, 20.0, 5.0)),
            true,
        ),
        ("offset.x", number(5.0), true),
        ("wrapped.0", number(0.3), true),
        ("kind", variant(&["One", "Two"], 1), true),
        ("form.side", number(0.7), true),
        ("form", variant(&forms, 1), true),
        ("form.0", number(3.0), true),
        ("form", variant(&forms, 3), false),
        ("maybe.0", number(3.5), true),
        ("maybe", variant(&["None", "Some"], 0), true),
        ("many[1]", FieldValue::Number(NumericValue::I32(50)), true),
        ("color", FieldValue::Color(Color::srgb(0.0, 0.0, 1.0)), true),
        ("small", FieldValue::Number(NumericValue::I32(300)), false),
        (
            "large",
            FieldValue::Number(NumericValue::I64(i64::MAX)),
            true,
        ),
        ("text", FieldValue::Text("other".into()), true),
        ("on", FieldValue::Bool(false), true),
        ("gone", number(1.0), false),
    ];
    for (path, edit, fits) in edits {
        let own = write_field(&mut expected, path, &edit, &registry, None);
        let described = write_described_field(&mut *value, path, &edit, schema);
        assert_eq!((own, described), (fits, fits), "{path}");
        let mut found = Whole::default();
        found.apply(&*value);
        assert_eq!(found, expected, "{path}");
    }
    assert_eq!(expected.size, 2.0);
}

#[derive(Resource, Default)]
struct MarkEdits(Vec<(String, bool)>);

fn marked(marks: [FieldMark; 3], size: f32) -> InspectorDetails {
    let (_, schemas) = describe::<Whole>();
    let schema = schemas.get(Whole::type_path()).unwrap();
    let mut value = default_dynamic(schema);
    let size = FieldValue::Number(NumericValue::F32(size));
    write_described_field(&mut *value, "size", &size, schema);
    let mut fields = described_field_entries(&*value, schema);
    for (path, mark) in ["size", "place", "part"].into_iter().zip(marks) {
        fields
            .iter_mut()
            .find(|field| field.path == path)
            .unwrap()
            .mark = mark;
    }
    InspectorDetails(vec![DetailsGroup {
        key: "game::Whole".into(),
        name: "Whole".into(),
        fields,
    }])
}

#[test]
fn a_mark_changes_without_replacing_the_widget() {
    let mut app = test_app();
    app.init_resource::<MarkEdits>().add_observer(
        |edit: On<FieldMarkEdit>, mut edits: ResMut<MarkEdits>| {
            edits.0.push((edit.path.clone(), edit.set));
        },
    );
    app.world_mut().resource_mut::<DetailsCollapsed>().row_limit = 100;
    let entity = inspect(&mut app, marked([FieldMark::Default; 3], 1.5));
    let button = |app: &mut App, path: &str| {
        let mut buttons = app
            .world_mut()
            .query_filtered::<(Entity, &InspectorField, &Visibility), With<InspectorFieldMark>>();
        let mut buttons = buttons.iter(app.world());
        let found = buttons.find(|(_, field, _)| field.path == path).unwrap();
        (found.0, *found.2)
    };
    assert_eq!(button(&mut app, "size").1, Visibility::Hidden);
    assert_eq!(button(&mut app, "place").1, Visibility::Hidden);

    let marks = [FieldMark::Set, FieldMark::Default, FieldMark::Missing];
    app.world_mut()
        .entity_mut(entity)
        .insert(marked(marks, 2.0));
    refresh(&mut app);
    let (reset, visibility) = button(&mut app, "size");
    assert_eq!(visibility, Visibility::Inherited);
    app.world_mut().trigger(Activate { entity: reset });
    let (set, _) = button(&mut app, "part");
    app.world_mut().trigger(Activate { entity: set });
    app.update();
    let edits = &app.world().resource::<MarkEdits>().0;
    assert_eq!(
        *edits,
        [("size".to_string(), false), ("part".to_string(), true)]
    );

    let marks = [FieldMark::Default, FieldMark::Default, FieldMark::Missing];
    let shown = app
        .world()
        .resource::<DetailsIndex>()
        .widget("game::Whole", "size");
    app.world_mut()
        .entity_mut(entity)
        .insert(marked(marks, 1.5));
    refresh(&mut app);
    let index = app.world().resource::<DetailsIndex>();
    assert_eq!(index.widget("game::Whole", "size"), shown);
    assert!(shown.is_some());
}

#[test]
fn a_target_limits_the_rows_of_a_described_value() {
    let (_, schemas) = describe::<Whole>();
    let schema = schemas.get(Whole::type_path()).unwrap();
    let value = default_dynamic(schema);
    let ty = FieldType::Described(Some(schema));
    let paths = walk_entries(&*value, ty, Shown::To("part.time"));
    let paths = paths.iter().map(|entry| entry.path.as_str());
    assert_eq!(paths.collect::<Vec<_>>(), ["part", "part.time"]);
}
