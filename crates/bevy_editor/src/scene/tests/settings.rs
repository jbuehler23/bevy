use bevy_camera::{ClearColor, Exposure, GlobalExposure};
use bevy_color::Color;
use bevy_inspector::InspectorDetails;
use bevy_light::{DirectionalLightShadowMap, GlobalAmbientLight, SceneRenderSettings};
use bevy_operations::prelude::*;
use bevy_remote::schemas::dynamic::OpaqueJson;
use serde_json::json;

use super::{
    documents::{open, show},
    *,
};

const SETTINGS: &str = "bevy_light::scene_settings::SceneRenderSettings";

fn settings_app() -> (App, Entity) {
    let (mut app, room, _) = scene_app();
    app.init_resource::<GlobalExposure>()
        .init_resource::<ClearColor>()
        .init_resource::<GlobalAmbientLight>()
        .init_resource::<DirectionalLightShadowMap>()
        .register_type::<SceneRenderSettings>();
    (app, room)
}

fn run<O: Operation>(app: &mut App, args: OperationArgs) {
    let outcome = app.world_mut().run_operation_with::<O>(args).unwrap();
    assert_eq!(outcome, OperationOutcome::Finished);
    app.update();
    app.update();
}

fn component(entity: Entity) -> OperationArgs {
    OperationArgs::new()
        .with("entity", entity)
        .with("component", String::from("SceneRenderSettings"))
}

fn exposure(app: &App) -> f32 {
    app.world().resource::<GlobalExposure>().ev100
}

fn value(app: &App, entity: Entity, path: &str) -> FieldValue {
    let details = app.world().get::<InspectorDetails>(entity).unwrap();
    let mut fields = details.0.iter().flat_map(|group| &group.fields);
    let field = fields.find(|field| field.path == path).unwrap();
    assert!(!field.annotations.read_only);
    field.value.clone()
}

/// Switches the optional field at `path` on in the details panel.
fn turn_on(app: &mut App, entity: Entity, path: &str) {
    let FieldValue::Variant { variants, .. } = value(app, entity, path) else {
        panic!("the field is no choice");
    };
    let selected = variants.iter().position(|name| name == "Some").unwrap();
    edit(
        app,
        entity,
        SETTINGS,
        path,
        FieldValue::Variant { variants, selected },
    );
}

#[test]
fn the_settings_of_a_scene_are_added_and_edited_in_the_details_panel() {
    let (mut app, room) = settings_app();
    select(&mut app, room);
    run::<AddComponent>(&mut app, component(room));
    assert_eq!(exposure(&app), Exposure::EV100_BLENDER);

    for path in ["exposure", "clear_color", "directional_light_shadow_map"] {
        turn_on(&mut app, room, path);
    }
    let world = app.world();
    assert_eq!(exposure(&app), Exposure::EV100_BLENDER);
    assert_eq!(*world.resource::<ClearColor>(), ClearColor::default());
    assert_eq!(world.resource::<DirectionalLightShadowMap>().size, 2048);

    let number = FieldValue::Number(NumericValue::F32(12.0));
    edit(&mut app, room, SETTINGS, "exposure.0.ev100", number);
    let color = FieldValue::Color(Color::srgb(1.0, 0.0, 0.0));
    edit(&mut app, room, SETTINGS, "clear_color.0.0", color);
    assert_eq!(exposure(&app), 12.0);
    let shown = app.world().resource::<ClearColor>().0;
    assert_eq!(shown.to_srgba(), Color::srgb(1.0, 0.0, 0.0).to_srgba());

    let written = text(&app, room);
    app.world_mut().despawn(room);
    app.update();
    assert_eq!(exposure(&app), Exposure::EV100_BLENDER);
    open(&mut app, "again.bsn", &written);
    app.update();
    assert_eq!(exposure(&app), 12.0);
    assert_eq!(app.world().resource::<ClearColor>().0, shown);
}

#[test]
fn the_settings_of_a_scene_follow_scripts_undo_and_the_active_tab() {
    let (mut app, room) = settings_app();
    app.insert_resource(GlobalExposure(Exposure { ev100: 4.0 }));
    run::<AddComponent>(&mut app, component(room));
    let written = json!({ "exposure": { "ev100": 13.0 } });
    let args = component(room).with("value", OpaqueJson(Some(written)));
    run::<SetComponent>(&mut app, args);
    assert_eq!(exposure(&app), 13.0);
    run::<UndoSceneEdit>(&mut app, OperationArgs::new());
    assert_eq!(exposure(&app), 4.0);
    run::<RedoSceneEdit>(&mut app, OperationArgs::new());
    assert_eq!(exposure(&app), 13.0);

    let hall = open(&mut app, "hall.bsn", "#Hall\n");
    app.update();
    assert_eq!(exposure(&app), 4.0);
    show(&mut app, room);
    app.update();
    assert_eq!(exposure(&app), 13.0);
    show(&mut app, hall);
    app.update();
    assert_eq!(exposure(&app), 4.0);
    show(&mut app, room);
    run::<RemoveComponent>(&mut app, component(room));
    assert_eq!(exposure(&app), 4.0);
}

#[test]
fn the_ambient_light_of_a_scene_is_edited_and_kept() {
    let (mut app, room) = settings_app();
    app.insert_resource(GlobalAmbientLight::NONE);
    let ambient_light = |app: &App| app.world().resource::<GlobalAmbientLight>().clone();
    select(&mut app, room);
    run::<AddComponent>(&mut app, component(room));
    assert_eq!(ambient_light(&app), GlobalAmbientLight::NONE);
    turn_on(&mut app, room, "ambient_light");
    assert_eq!(ambient_light(&app), GlobalAmbientLight::default());

    let color = Color::srgb(1.0, 0.0, 0.0);
    for (path, value) in [
        ("color", FieldValue::Color(color)),
        ("brightness", FieldValue::Number(NumericValue::F32(500.0))),
        ("affects_lightmapped_meshes", FieldValue::Bool(false)),
    ] {
        let path = format!("ambient_light.0.{path}");
        edit(&mut app, room, SETTINGS, &path, value);
    }
    let edited = ambient_light(&app);
    assert_eq!(edited.color.to_linear(), color.to_linear());
    assert_eq!(edited.brightness, 500.0);
    assert!(!edited.affects_lightmapped_meshes);

    let written = json!({ "ambient_light": { "brightness": 40.0 } });
    let args = component(room).with("value", OpaqueJson(Some(written)));
    run::<SetComponent>(&mut app, args);
    assert_eq!(ambient_light(&app).brightness, 40.0);
    run::<UndoSceneEdit>(&mut app, OperationArgs::new());
    assert_eq!(ambient_light(&app), edited);

    let written = text(&app, room);
    app.world_mut().despawn(room);
    app.update();
    assert_eq!(ambient_light(&app), GlobalAmbientLight::NONE);
    open(&mut app, "again.bsn", &written);
    app.update();
    assert_eq!(ambient_light(&app), edited);
}
