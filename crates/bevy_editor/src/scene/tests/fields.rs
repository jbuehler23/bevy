use alloc::sync::Arc;

use bevy_annotations::{ReadOnly, ValueRange};
use bevy_ecs::component::Component;
use bevy_inspector::{
    details_panel::{FieldEntry, FieldMark},
    DetailsGroup,
};
use bevy_reflect::TypeRegistry;
use bevy_remote::schemas::{index::SchemaRegistry, SchemaTypesMetadata};
use bevy_scene_document::undo_scene_edit;

use super::*;

#[derive(Component, Reflect)]
#[reflect(Component, Default)]
struct Door {
    #[reflect(@ValueRange(0.0..=2.0))]
    width: f32,
    text: String,
    handle: Knob,
    #[reflect(@ReadOnly)]
    made: u32,
    opens: Option<Entity>,
    pair: (u8, u8),
}

impl Default for Door {
    fn default() -> Self {
        Self {
            width: 1.0,
            text: "Open".into(),
            handle: Knob::default(),
            made: 3,
            opens: None,
            pair: (1, 2),
        }
    }
}

#[derive(Reflect, Default)]
#[reflect(Default)]
struct Knob {
    round: bool,
    size: f32,
}

#[derive(Component, Reflect)]
#[reflect(Component)]
struct Sign {
    letters: u32,
}

mod newer {
    use super::*;

    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    #[type_path = "bevy_editor::scene::tests::fields"]
    pub struct Door {
        pub width: f32,
        pub locked: bool,
    }
}

pub(super) fn describe(register: fn(&mut TypeRegistry)) -> SceneTypes {
    let mut types = TypeRegistry::default();
    register(&mut types);
    let mut world = World::new();
    for (_, component) in types.iter_with_data::<ReflectComponent>() {
        component.register_component(&mut world);
    }
    let schemas = SchemaRegistry::from_type_registry(
        &types,
        &SchemaTypesMetadata::default(),
        world.components(),
    );
    SceneTypes::new(Arc::new(schemas))
}

fn types() -> SceneTypes {
    describe(|types| {
        types.register::<Door>();
        types.register::<Sign>();
    })
}

const TEXT: &str = "#Hall
// The way in.
Door {
    // Wide.
    width: 1.5,
}
";

pub(super) fn door_app(text: &str) -> (App, Entity) {
    let mut app = app_with(|app| {
        app.add_plugins(EditorScenePlugin)
            .register_type::<Name>()
            .register_type::<Lamp>();
    });
    let world = app.world_mut();
    world.insert_resource(types());
    let hall = open_scene(world, text).unwrap();
    world.entity_mut(hall).insert(PreviewScene);
    select(&mut app, hall);
    settle(&mut app);
    (app, hall)
}

pub(super) fn settle(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

fn group(app: &App, entity: Entity, name: &str) -> DetailsGroup {
    let details = app.world().get::<InspectorDetails>(entity).unwrap();
    let mut groups = details.0.iter();
    groups.find(|group| group.name == name).unwrap().clone()
}

fn row(app: &App, entity: Entity, path: &str) -> FieldEntry {
    let group = group(app, entity, "Door");
    let mut fields = group.fields.into_iter();
    fields.find(|field| field.path == path).unwrap()
}

fn change_mark<C: TypePath>(app: &mut App, entity: Entity, path: &str, set: bool) {
    app.world_mut().trigger(FieldMarkEdit {
        entity,
        source: InspectorSource::Local,
        component: C::type_path().into(),
        path: path.into(),
        set,
    });
    settle(app);
}

fn number(value: f32) -> FieldValue {
    FieldValue::Number(NumericValue::F32(value))
}

#[test]
fn a_described_entry_is_edited_like_one_of_the_app() {
    let (mut app, hall) = door_app(TEXT);
    assert!(app.world().get::<SceneProblems>(hall).is_none());
    assert_eq!(row(&app, hall, "width").value, number(1.5));
    assert_eq!(row(&app, hall, "width").mark, FieldMark::Set);
    assert_eq!(
        row(&app, hall, "text").value,
        FieldValue::Text("Open".into())
    );
    assert_eq!(row(&app, hall, "text").mark, FieldMark::Default);
    assert_eq!(row(&app, hall, "handle").mark, FieldMark::Default);
    assert_eq!(
        row(&app, hall, "preview").value,
        FieldValue::Label("Not drawn".into())
    );

    let door = Door::type_path();
    edit(&mut app, hall, door, "width", number(9.0));
    edit(&mut app, hall, door, "handle.size", number(0.1));
    edit(
        &mut app,
        hall,
        door,
        "text",
        FieldValue::Text("Open".into()),
    );
    let edited = TEXT
        .replace("1.5,", "2.0,\n    handle: Knob { size: 0.1 },")
        .to_string();
    assert_eq!(text(&app, hall), edited);
    assert_eq!(row(&app, hall, "handle").mark, FieldMark::Set);
    assert_eq!(row(&app, hall, "handle.size").mark, FieldMark::Set);
    assert_eq!(row(&app, hall, "handle.round").mark, FieldMark::Default);

    change_mark::<Door>(&mut app, hall, "handle.size", false);
    assert_eq!(text(&app, hall), TEXT.replace("1.5", "2.0"));
    change_mark::<Door>(&mut app, hall, "width", false);
    assert_eq!(text(&app, hall), "#Hall\n// The way in.\nDoor\n");
    assert_eq!(row(&app, hall, "width").mark, FieldMark::Default);
    assert_eq!(row(&app, hall, "width").value, number(1.0));

    for expected in [TEXT.replace("1.5", "2.0"), edited] {
        assert!(undo_scene_edit(app.world_mut(), hall).is_some());
        assert_eq!(text(&app, hall), expected);
    }
    assert!(undo_scene_edit(app.world_mut(), hall).is_some());
    assert!(undo_scene_edit(app.world_mut(), hall).is_some());
    assert_eq!(text(&app, hall), TEXT);
    assert!(undo_scene_edit(app.world_mut(), hall).is_none());
}

#[test]
fn a_drag_of_a_described_field_is_one_step() {
    let (mut app, hall) = door_app(TEXT);
    for (value, is_final) in [(0.5, false), (0.25, false), (0.75, true)] {
        app.world_mut().trigger(FieldEdit {
            entity: hall,
            source: InspectorSource::Local,
            component: Door::type_path().into(),
            path: "width".into(),
            value: number(value),
            is_final,
        });
        settle(&mut app);
    }
    assert_eq!(text(&app, hall), TEXT.replace("1.5", "0.75"));
    assert!(undo_scene_edit(app.world_mut(), hall).is_some());
    assert_eq!(text(&app, hall), TEXT);
}

#[test]
fn a_field_without_text_is_read_only_and_says_why() {
    let (mut app, hall) = door_app(TEXT);
    for (path, reason) in [("opens", "entity"), ("pair", "tuple")] {
        let row = row(&app, hall, path);
        assert!(row.annotations.read_only, "{path}");
        assert_eq!(row.mark, FieldMark::None);
        let FieldValue::Label(shown) = row.value else {
            panic!("{path} is a text");
        };
        assert!(shown.contains(reason), "{shown}");
    }
    assert!(row(&app, hall, "pair.0").annotations.read_only);
    let made = FieldValue::Number(NumericValue::I64(4));
    edit(&mut app, hall, Door::type_path(), "made", made);
    assert_eq!(text(&app, hall), TEXT);
}

#[test]
fn a_field_without_a_default_is_set_first() {
    let (mut app, hall) = door_app("#Hall\nDoor\nSign\n");
    let sign = group(&app, hall, "Sign");
    assert_eq!(sign.fields[0].label, "problem");
    assert_eq!(sign.fields[1].mark, FieldMark::Missing);
    change_mark::<Sign>(&mut app, hall, "letters", true);
    assert_eq!(text(&app, hall), "#Hall\nDoor\nSign { letters: 0 }\n");
    let sign = group(&app, hall, "Sign");
    assert_eq!(sign.fields[0].label, "letters");
    assert_eq!(sign.fields[0].mark, FieldMark::Set);
}

#[test]
fn the_rows_follow_the_description() {
    let (mut app, hall) = door_app(TEXT);
    let paths = |app: &App| {
        let fields = group(app, hall, "Door").fields.into_iter();
        fields.map(|field| field.path).collect::<Vec<_>>()
    };
    app.world_mut().remove_resource::<SceneTypes>();
    app.world_mut().insert_resource(SceneTypes::default());
    settle(&mut app);
    assert_eq!(paths(&app), ["#problem 0", "width"]);
    assert!(row(&app, hall, "width").annotations.read_only);

    app.world_mut().insert_resource(types());
    settle(&mut app);
    assert_eq!(row(&app, hall, "width").mark, FieldMark::Set);
    edit(
        &mut app,
        hall,
        Door::type_path(),
        "text",
        FieldValue::Text("Push".into()),
    );

    let newer = describe(TypeRegistry::register::<newer::Door>);
    app.world_mut().insert_resource(newer);
    settle(&mut app);
    assert_eq!(paths(&app), ["#problem 0", "width", "locked", "preview"]);
    let FieldValue::Label(problem) = row(&app, hall, "#problem 0").value else {
        panic!("a problem is a text");
    };
    assert!(problem.contains("`text`"), "{problem}");
    edit(
        &mut app,
        hall,
        Door::type_path(),
        "locked",
        FieldValue::Bool(true),
    );
    let expected = TEXT.replace("1.5,", "1.5,\n    text: \"Push\",\n    locked: true,");
    assert_eq!(text(&app, hall), expected);
}

#[test]
fn rows_of_the_app_show_what_the_scene_sets() {
    let (mut app, hall) = door_app("#Hall\nLamp { power: 0.5 }\n");
    let lamp = |app: &App| {
        let fields = group(app, hall, "Lamp").fields.into_iter();
        fields.map(|field| field.mark).collect::<Vec<_>>()
    };
    assert_eq!(lamp(&app), [FieldMark::Set, FieldMark::Default]);
    change_mark::<Lamp>(&mut app, hall, "power", false);
    assert_eq!(text(&app, hall), "#Hall\nLamp\n");
    assert_eq!(lamp(&app), [FieldMark::Default, FieldMark::Default]);
    let preview = preview_of(app.world(), hall).unwrap();
    assert_eq!(app.world().get::<Lamp>(preview), Some(&Lamp::default()));
}
