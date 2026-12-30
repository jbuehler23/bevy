use bevy_camera::visibility::Visibility;
use bevy_inspector::{icons, ComponentIcons, InspectorComponents};
use bevy_light::{
    DirectionalLight, FogVolume, IrradianceVolume, LightProbe, PointLight, SpotLight,
};
use bevy_scene_document::add_scene_component;

use super::{
    fields::{describe, door_app, settle},
    *,
};

#[test]
fn components_have_the_icons_registered_for_their_paths() {
    let (app, _) = door_app("#Hall\n");
    let icons = app.world().resource::<ComponentIcons>();
    let of = |path: &str| icons.of_component(path);
    for path in [
        DirectionalLight::type_path(),
        PointLight::type_path(),
        SpotLight::type_path(),
        bevy_light::RectLight::type_path(),
        bevy_light::AmbientLight::type_path(),
    ] {
        assert_eq!(of(path), Some(icons::LIGHT), "{path}");
    }
    for path in [
        FogVolume::type_path(),
        LightProbe::type_path(),
        IrradianceVolume::type_path(),
    ] {
        assert_eq!(of(path), Some(icons::VOLUME), "{path}");
    }
    for path in [
        bevy_camera::Camera::type_path(),
        bevy_camera::Camera2d::type_path(),
        bevy_camera::Camera3d::type_path(),
    ] {
        assert_eq!(of(path), Some(icons::CAMERA), "{path}");
    }
    for path in [
        bevy_mesh::Mesh2d::type_path(),
        Mesh3d::type_path(),
        WorldAssetRoot::type_path(),
    ] {
        assert_eq!(of(path), Some(icons::MESH), "{path}");
    }
    let transform = Transform::type_path();
    assert_eq!(of(transform), Some(icons::ORIENTATION_LOCAL));
    let global = bevy_transform::components::GlobalTransform::type_path();
    assert_eq!(of(global), Some(icons::ORIENTATION_GLOBAL));
    assert_eq!(of(Visibility::type_path()), Some(icons::EYE));
    assert_eq!(of(ChildOf::type_path()), Some(icons::RELATION_PARENT_CHILD));
    assert_eq!(
        of(Children::type_path()),
        Some(icons::RELATION_PARENT_CHILD)
    );
}

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Unknown;

#[test]
fn entities_of_a_scene_list_the_components_they_are_written_with() {
    let (mut app, hall) = door_app("#Hall\nLamp { power: 0.5 }\n");
    let listed = |app: &App| {
        app.world()
            .get::<InspectorComponents>(hall)
            .unwrap()
            .clone()
    };
    assert_eq!(listed(&app).0, [Lamp::type_path()]);

    let types = describe(|types| {
        types.register::<Lamp>();
        types.register::<Unknown>();
    });
    app.world_mut().insert_resource(types);
    settle(&mut app);
    let unknown = SceneComponent::Described(Unknown::type_path().into());
    let step = SceneEdit::new("Add");
    edit_scene(app.world_mut(), hall, step, |world| {
        add_scene_component(world, hall, &unknown)
    })
    .unwrap();
    settle(&mut app);
    assert_eq!(listed(&app).0, [Lamp::type_path(), Unknown::type_path()]);
}
