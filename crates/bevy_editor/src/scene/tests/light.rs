use bevy_camera::{visibility::RenderLayers, Camera3d};
use bevy_light::{DirectionalLight, PointLight};

use super::*;
use crate::viewport::tests::viewport_camera;

fn lights(app: &mut App) -> Vec<Entity> {
    let world = app.world_mut();
    let mut lights = world.query_filtered::<Entity, With<DirectionalLight>>();
    lights.iter(world).collect()
}

#[test]
fn a_scene_without_a_light_is_lit_for_the_editor_camera_only() {
    let (mut app, room, _) = scene_app();
    let game_camera = app.world_mut().spawn(Camera3d::default()).id();
    let text = scene_text(app.world(), room).unwrap().unwrap();
    app.update();
    let camera = viewport_camera(&mut app);
    let light = lights(&mut app);
    assert_eq!(light.len(), 1);
    let world = app.world();
    assert_eq!(world.get::<ChildOf>(light[0]).unwrap().parent(), camera);
    let layers = world.get::<RenderLayers>(light[0]).unwrap();
    assert!(world
        .get::<RenderLayers>(camera)
        .unwrap()
        .intersects(layers));
    let game_layers = world.get::<RenderLayers>(game_camera).cloned();
    assert!(!game_layers.unwrap_or_default().intersects(layers));
    assert_eq!(scene_text(world, room).unwrap().unwrap(), text);
}

#[test]
fn a_light_in_the_preview_takes_the_place_of_the_one_of_the_editor() {
    let (mut app, _, lamp) = scene_app();
    let preview = preview_of(app.world(), lamp).unwrap();
    let light = app
        .world_mut()
        .spawn((PointLight::default(), ChildOf(preview)))
        .id();
    app.update();
    app.update();
    assert!(lights(&mut app).is_empty());
    app.world_mut().despawn(light);
    app.update();
    app.update();
    assert_eq!(lights(&mut app).len(), 1);
}

#[test]
fn an_app_without_an_open_scene_is_not_lit() {
    let (mut app, room, _) = scene_app();
    app.world_mut().despawn(room);
    app.update();
    app.update();
    assert!(lights(&mut app).is_empty());
}
