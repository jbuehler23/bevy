use super::*;
use core::any::TypeId;

use crate::details_panel::{
    described_field_entries, described_field_entry, field_entry, write_described_field,
    write_field, AssetFieldWidget, InspectorAsset,
};
use bevy_annotations::DisplayScale;
use bevy_asset::{Asset, AssetServer, Assets, Handle, HandleTemplate};
use bevy_color::Color;
use bevy_ecs::component::Components;
use bevy_math::Vec3;
use bevy_reflect::{Access, PartialReflect, Reflect, ReflectPath, TypePath, TypeRegistry};
use bevy_remote::schemas::{
    asset_value::AssetValue,
    dynamic::{default_dynamic, replace_dynamic},
    index::SchemaRegistry,
    SchemaTypesMetadata,
};

#[derive(Asset, Reflect, Debug, Default)]
struct Sound;

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Bell {
    sound: Handle<Sound>,
    #[reflect(@ReadOnly)]
    fixed: Handle<Sound>,
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct BellTemplate {
    sound: HandleTemplate<Sound>,
}

#[derive(Component, Reflect, Debug, Default)]
#[reflect(Component, Default)]
struct Horn {
    sound: Option<Handle<Sound>>,
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct HornTemplate {
    sound: Option<HandleTemplate<Sound>>,
}

fn sound(path: Option<&str>) -> FieldValue {
    FieldValue::Asset {
        asset_type: Sound::type_path().to_string(),
        path: path.map(ToString::to_string),
        value: None,
    }
}

fn bell_app() -> App {
    let mut app = test_app();
    app.init_asset::<Sound>()
        .register_asset_reflect::<Sound>()
        .register_type::<Bell>()
        .register_type::<BellTemplate>()
        .register_type::<Horn>()
        .register_type::<HornTemplate>()
        .insert_resource(InspectorSources::local())
        .init_resource::<bevy_text::FontCx>()
        .init_resource::<bevy_text::LayoutCx>()
        .init_resource::<bevy_clipboard::Clipboard>()
        .add_systems(bevy_app::Update, bevy_text::apply_text_edits);
    app
}

fn held(app: &App, entity: Entity) -> Option<String> {
    let bell = app.world().get::<Bell>(entity).unwrap();
    bell.sound.path().map(ToString::to_string)
}

#[test]
fn a_handle_has_the_type_and_the_path_of_its_asset() {
    let app = bell_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let assets = app.world().resource::<AssetServer>();
    let bell = Bell {
        sound: assets.load("bell.ogg#Loud"),
        fixed: assets.load("fixed.ogg"),
    };
    let entries = field_entries(&bell, &registry);
    assert_eq!(entry(&entries, "sound").value, sound(Some("bell.ogg#Loud")));
    assert_eq!(
        entry(&entries, "fixed").value,
        FieldValue::Label("fixed.ogg".into())
    );

    let entries = field_entries(&Bell::default(), &registry);
    assert_eq!(entry(&entries, "sound").value, sound(None));
    assert_eq!(
        entry(&entries, "fixed").value,
        FieldValue::Label("Handle<Sound>".into())
    );
}

#[test]
fn the_handle_of_an_asset_without_a_path_is_a_label() {
    let mut app = bell_app();
    let sound = app.world_mut().resource_mut::<Assets<Sound>>().add(Sound);
    let bell = Bell {
        sound: sound.clone(),
        ..Default::default()
    };
    let template = BellTemplate {
        sound: HandleTemplate::Handle(sound),
    };
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let label = FieldValue::Label("Handle<Sound>".into());
    let entries = field_entries(&bell, &registry);
    assert_eq!(entry(&entries, "sound").value, label);
    let entries = field_entries(&template, &registry);
    assert!(matches!(
        entry(&entries, "sound").value,
        FieldValue::Label(_)
    ));
}

#[test]
fn a_handle_is_written_from_a_path() {
    let app = bell_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let assets = app.world().resource::<AssetServer>();
    let mut bell = Bell::default();
    let new = sound(Some("bell.ogg"));
    assert!(!write_field(&mut bell, "sound", &new, &registry, None));
    assert!(write_field(
        &mut bell,
        "sound",
        &new,
        &registry,
        Some(assets)
    ));
    assert_eq!(bell.sound.path().unwrap().to_string(), "bell.ogg");
    assert!(!write_field(
        &mut bell,
        "fixed",
        &new,
        &registry,
        Some(assets)
    ));
    assert!(write_field(
        &mut bell,
        "sound",
        &sound(None),
        &registry,
        Some(assets)
    ));
    assert_eq!(bell.sound, Handle::default());

    let mut template = BellTemplate::default();
    assert!(write_field(
        &mut template,
        "sound",
        &new,
        &registry,
        Some(assets)
    ));
    let entries = field_entries(&template, &registry);
    assert_eq!(entry(&entries, "sound").value, new);
    assert!(write_field(
        &mut template,
        "sound",
        &sound(None),
        &registry,
        None
    ));
    let entries = field_entries(&template, &registry);
    assert_eq!(entry(&entries, "sound").value, sound(None));
}

#[test]
fn a_described_handle_has_the_type_and_the_path_of_its_asset() {
    let app = bell_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let schemas = SchemaRegistry::from_type_registry(
        &registry,
        &SchemaTypesMetadata::default(),
        &Components::default(),
    );
    let schema = schemas.get(Bell::type_path()).unwrap();
    let mut value = default_dynamic(schema);
    let new = sound(Some("bell.ogg#Loud"));
    for value_given in [sound(None), new, sound(None)] {
        assert!(write_described_field(
            &mut *value,
            "sound",
            &value_given,
            schema
        ));
        let entries = described_field_entries(&*value, schema);
        assert_eq!(entry(&entries, "sound").value, value_given);
    }
}

#[test]
fn an_optional_handle_is_one_asset_field() {
    let app = bell_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let assets = app.world().resource::<AssetServer>();
    let schemas = SchemaRegistry::from_type_registry(
        &registry,
        &SchemaTypesMetadata::default(),
        &Components::default(),
    );
    let schema = schemas.get(Horn::type_path()).unwrap();
    let mut horn = Horn::default();
    let mut template = HornTemplate::default();
    let mut described = default_dynamic(schema);
    for path in [None, Some("horn.ogg#Loud"), Some("low.ogg"), None] {
        let new = sound(path);
        for value in [&mut horn as &mut dyn PartialReflect, &mut template] {
            assert!(write_field(value, "sound", &new, &registry, Some(assets)));
            let entries = field_entries(value, &registry);
            assert_eq!(entries.len(), 1);
            assert_eq!(entry(&entries, "sound").value, new);
        }
        let held = horn.sound.as_ref().map(|it| it.path().unwrap().to_string());
        assert_eq!(held.as_deref(), path);
        assert!(write_described_field(
            &mut *described,
            "sound",
            &new,
            schema
        ));
        let entries = described_field_entries(&*described, schema);
        assert_eq!(entries.len(), 1);
        assert_eq!(entry(&entries, "sound").value, new);
    }
}

#[test]
fn a_typed_path_is_loaded_when_the_input_loses_focus() {
    let mut app = bell_app();
    let entity = inspect(&mut app, Bell::default());
    let input = field_widget(&mut app, "sound");
    assert_eq!(input_text(&app, input), "");

    type_text(&mut app, input, "bell.ogg#Loud");
    assert_eq!(held(&app, entity), None);
    app.world_mut().trigger(FocusLost { entity: input });
    settle(&mut app);
    assert_eq!(held(&app, entity).as_deref(), Some("bell.ogg#Loud"));

    let input = field_widget(&mut app, "sound");
    type_text(&mut app, input, "bell.ogg#");
    app.world_mut().trigger(FocusLost { entity: input });
    settle(&mut app);
    assert_eq!(held(&app, entity).as_deref(), Some("bell.ogg#Loud"));
    assert_eq!(input_text(&app, input), "bell.ogg#Loud");

    type_text(&mut app, input, "");
    app.world_mut().trigger(FocusLost { entity: input });
    settle(&mut app);
    assert_eq!(held(&app, entity), None);
}

#[test]
fn an_asset_widget_replaces_the_input_and_follows_the_handle() {
    #[derive(Resource, Default)]
    struct Shown(Vec<Option<String>>);

    let mut app = bell_app();
    app.init_resource::<Shown>()
        .insert_resource(AssetFieldWidget::new(|world, node| {
            let path = world.get::<InspectorAsset>(node).unwrap().path.clone();
            assert_eq!(world.get::<InspectorField>(node).unwrap().path, "sound");
            world.resource_mut::<Shown>().0.push(path);
        }));
    let entity = inspect(&mut app, Bell::default());
    settle(&mut app);
    let node = field_widget(&mut app, "sound");
    assert!(app.world().get::<EditableText>(node).is_none());

    let new = app.world().resource::<AssetServer>().load("bell.ogg");
    app.world_mut().get_mut::<Bell>(entity).unwrap().sound = new;
    settle(&mut app);
    assert_eq!(field_widget(&mut app, "sound"), node);
    let shown = &app.world().resource::<Shown>().0;
    assert_eq!(*shown, [None, Some("bell.ogg".to_string())]);
}

#[derive(Reflect, Debug, Default, Clone)]
#[reflect(Default, Clone)]
struct Chime {
    #[reflect(@ValueRange(0.0..=4.0), @DisplayScale(2.0), @DisplayName("size"))]
    half_size: Vec3,
    color: Color,
}

fn chime() -> Chime {
    Chime {
        half_size: Vec3::new(0.5, 1.0, 1.5),
        color: Color::WHITE,
    }
}

fn with_value(value: impl Reflect) -> Box<dyn PartialReflect> {
    let type_path = value.reflect_type_info().type_path();
    let handle = TypeId::of::<Handle<Sound>>();
    let value = AssetValue::new(Some(handle), type_path, Box::new(value));
    replace_dynamic(&Bell::default(), &[Access::Field("sound".into())], &value)
}

#[test]
fn a_value_in_place_of_an_asset_has_rows() {
    let app = bell_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    let mut bell = with_value(chime());
    let entries = field_entries(&*bell, &registry);
    let shown = FieldValue::Asset {
        asset_type: Sound::type_path().to_string(),
        path: None,
        value: Some(Chime::type_path().to_string()),
    };
    assert_eq!(entry(&entries, "sound").value, shown);
    let size = entry(&entries, "sound.0.half_size");
    assert_eq!((size.label.as_str(), size.depth), ("size", 1));
    let width = entry(&entries, "sound.0.half_size.x");
    assert_eq!(width.value, float(1.0));
    assert_eq!(width.limit, Some(NumericRange::F32(0.0..=8.0)));
    assert!(matches!(
        entry(&entries, "sound.0.color").value,
        FieldValue::Color(_)
    ));

    let path = "sound.0.half_size.y";
    for (shown, stored) in [(5.0, 2.5), (-1.0, 0.0), (10.0, 4.0)] {
        assert!(write_field(
            &mut *bell,
            path,
            &float(shown),
            &registry,
            None
        ));
        let field = path.reflect_element(&*bell).unwrap();
        assert_eq!(field.try_downcast_ref(), Some(&stored), "{shown}");
        let entry = field_entry(&*bell, path, &registry).unwrap();
        assert_eq!(entry.value, float(stored * 2.0));
    }

    let entries = field_entries(&*with_value(Color::BLACK), &registry);
    assert!(matches!(
        entry(&entries, "sound.0").value,
        FieldValue::Color(_)
    ));
}

#[test]
fn a_value_in_place_of_a_described_asset_has_rows() {
    let mut registry = TypeRegistry::new();
    registry.register::<Bell>();
    registry.register::<Chime>();
    let schemas = SchemaRegistry::from_type_registry(
        &registry,
        &SchemaTypesMetadata::default(),
        &Components::default(),
    );
    let ty = schemas.get(Bell::type_path()).unwrap();
    let chime = default_dynamic(schemas.get(Chime::type_path()).unwrap());
    let chime = AssetValue::new(None, Chime::type_path(), chime);
    let path = [Access::Field("sound".into())];
    let mut bell = replace_dynamic(&*default_dynamic(ty), &path, &chime);
    let path = "sound.0.half_size.x";
    assert!(write_described_field(&mut *bell, path, &float(3.0), ty));
    let field = path.reflect_element(&*bell).unwrap();
    assert_eq!(field.try_downcast_ref(), Some(&1.5f32));
    let entry = described_field_entry(&*bell, path, ty).unwrap();
    assert_eq!(entry.value, float(3.0));
    assert_eq!(entry.limit, Some(NumericRange::F32(0.0..=8.0)));
}

#[test]
fn a_scaled_number_is_edited_as_it_is_shown() {
    #[derive(Component, Reflect, Default)]
    #[reflect(Component, Default)]
    struct Door {
        #[reflect(@DisplayScale(2.0))]
        half_width: f32,
        #[reflect(@DisplayScale(0.5))]
        doubled: i32,
    }
    let mut app = test_app();
    app.register_type::<Door>();
    let door = app.world_mut().spawn(Door::default()).id();
    edit_component::<Door>(&mut app, door, "half_width", float(3.0));
    edit_component::<Door>(&mut app, door, "doubled", int(4));
    let door = app.world().get::<Door>(door).unwrap();
    assert_eq!((door.half_width, door.doubled), (1.5, 8));
    let entries = field_entries(door, &TypeRegistry::new());
    assert_eq!(entry(&entries, "half_width").value, float(3.0));
    assert_eq!(
        entry(&entries, "doubled").value,
        FieldValue::Number(NumericValue::I32(4))
    );
}
