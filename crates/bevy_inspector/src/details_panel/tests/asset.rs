use super::*;
use crate::details_panel::{
    described_field_entries, write_described_field, write_field, AssetFieldWidget, InspectorAsset,
};
use bevy_asset::{Asset, AssetServer, Assets, Handle, HandleTemplate};
use bevy_ecs::component::Components;
use bevy_reflect::{Reflect, TypePath};
use bevy_remote::schemas::{dynamic::default_dynamic, index::SchemaRegistry, SchemaTypesMetadata};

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

fn sound(path: Option<&str>) -> FieldValue {
    FieldValue::Asset {
        asset_type: Sound::type_path().to_string(),
        path: path.map(ToString::to_string),
    }
}

fn bell_app() -> App {
    let mut app = test_app();
    app.init_asset::<Sound>()
        .register_asset_reflect::<Sound>()
        .register_type::<Bell>()
        .register_type::<BellTemplate>()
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
