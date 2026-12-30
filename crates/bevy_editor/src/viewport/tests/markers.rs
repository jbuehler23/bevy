use core::any::TypeId;

use bevy_camera::{visibility::VisibilityClass, OrthographicProjection};
use bevy_color::Color;
use bevy_gizmos::{retained::Gizmo, GizmoAsset};
use bevy_inspector::InspectorLocked;
use bevy_light::{PointLight, SpotLight};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};
use bevy_scene_document::{preview_of, SceneDocument, SceneNode};

use super::{
    selection::{drag_box, hold_key, screen},
    *,
};
use crate::viewport::markers::{MarkedEntities, MarkerLines, RegisteredMarkers, ShowMarkers};

#[derive(Component, Reflect, Default)]
#[reflect(Component, Default)]
struct Torch;

const SCENE: &str = "#Room
Transform
Children [
    #Light
    PointLight
    Transform { translation: Vec3 { x: -1.5 } }
    --
    #Start
    Transform { translation: Vec3 { x: 1.5 } }
    --
    #Lights
    Transform { translation: Vec3 { y: 1.0 } }
    Children [
        #Inner
        PointLight
        Transform { translation: Vec3 { x: 1.0 } }
    ]
    --
    #Model
    Transform { translation: Vec3 { z: 1.0 } }
]
";

fn marker_app(scene: &str) -> (App, Entity) {
    let mut app = app_with(|app| {
        app.world_mut()
            .spawn((Camera3d::default(), Transform::from_xyz(0.0, 0.0, 5.0)));
        app.add_plugins(EditorScenePlugin)
            .init_asset::<GizmoAsset>()
            .register_type::<Name>()
            .register_type::<Children>()
            .register_type::<PointLight>()
            .register_type::<SpotLight>()
            .register_type::<Torch>()
            .register_type::<Transform>();
    });
    let world = app.world_mut();
    let root = open_scene(world, scene).unwrap();
    world
        .entity_mut(root)
        .insert(EditorDocument::new("room.bsn"));
    activate_document(world, root);
    settle(&mut app);
    for name in ["Model", "Hall"] {
        if let Some(model) = find(&mut app, name) {
            let preview = preview_of(app.world(), model).unwrap();
            let mesh = cube(&mut app, Vec3::ZERO);
            app.world_mut()
                .entity_mut(mesh)
                .insert((drawn(), ChildOf(preview)));
        }
    }
    settle(&mut app);
    (app, root)
}

fn settle(app: &mut App) {
    for _ in 0..3 {
        app.update();
    }
}

fn drawn() -> VisibilityClass {
    VisibilityClass([TypeId::of::<Mesh3d>()].into_iter().collect())
}

fn find(app: &mut App, name: &str) -> Option<Entity> {
    let world = app.world_mut();
    let mut named = world.query_filtered::<(Entity, &Name), With<SceneNode>>();
    let found = named.iter(world).find(|(_, own)| own.as_str() == name);
    found.map(|(entity, _)| entity)
}

/// The names of the marked entities, with whether they have a shape of their own.
fn marked(app: &App) -> Vec<(String, bool)> {
    let world = app.world();
    let marked = &world.resource::<MarkedEntities>().entities;
    let mut names = marked
        .iter()
        .map(|marked| {
            let name = world.get::<Name>(marked.selects).unwrap();
            (name.to_string(), marked.shape.is_some())
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    names
}

fn lines(app: &mut App) -> Vec<(Vec3, bevy_color::LinearRgba)> {
    let world = app.world_mut();
    let mut drawings = world.query_filtered::<&Gizmo, With<MarkerLines>>();
    let handles = drawings.iter(world).map(|gizmo| gizmo.handle.clone());
    let handles = handles.collect::<Vec<_>>();
    let assets = world.resource::<Assets<GizmoAsset>>();
    handles
        .iter()
        .filter_map(|handle| assets.get(handle))
        .flat_map(|asset| {
            let buffer = asset.buffer();
            let places = buffer.list_positions.iter().copied();
            places.zip(buffer.list_colors.iter().copied())
        })
        .collect()
}

#[test]
fn only_what_draws_nothing_and_is_no_group_has_a_marker() {
    let (mut app, _) = marker_app(SCENE);
    let all = [("Inner", true), ("Light", true), ("Start", false)];
    let all = all.map(|(name, shape)| (name.to_string(), shape));
    assert_eq!(marked(&app), all);

    let start = find(&mut app, "Start").unwrap();
    let preview = preview_of(app.world(), start).unwrap();
    app.world_mut().entity_mut(preview).insert(drawn());
    app.update();
    assert_eq!(marked(&app), all[..2]);
    app.world_mut()
        .entity_mut(preview)
        .remove::<VisibilityClass>()
        .insert(Visibility::Hidden);
    settle(&mut app);
    assert_eq!(marked(&app), all[..2]);
    app.world_mut()
        .entity_mut(preview)
        .insert(Visibility::Visible);
    settle(&mut app);
    assert_eq!(marked(&app), all);
}

#[test]
fn a_group_with_a_component_of_its_own_has_a_marker() {
    let (app, _) = marker_app(
        "#Room
Transform
Children [
    #Player
    Torch
    Transform
    Children [
        #Eye
        PointLight
        Transform
    ]
    --
    #Door
    game::Door
    Transform
    --
    #Hall
    Torch
    Transform
]
",
    );
    let expected = [("Door", false), ("Eye", true), ("Player", false)];
    let expected = expected.map(|(name, shape)| (name.to_string(), shape));
    assert_eq!(marked(&app), expected);
}

#[test]
fn an_included_light_selects_the_entity_that_includes_it() {
    let (mut app, _) = marker_app(SCENE);
    let model = find(&mut app, "Model").unwrap();
    let preview = preview_of(app.world(), model).unwrap();
    let world = app.world_mut();
    world.spawn((
        PointLight::default(),
        Transform::default(),
        ChildOf(preview),
    ));
    world.spawn((Transform::default(), ChildOf(preview)));
    settle(&mut app);
    let marked = marked(&app);
    let model = marked.iter().filter(|(name, _)| name == "Model");
    assert_eq!(model.collect::<Vec<_>>(), [&("Model".to_string(), true)]);
}

#[test]
fn a_shape_can_be_registered_for_any_component() {
    let (mut app, _) = marker_app(SCENE);
    let start = find(&mut app, "Start").unwrap();
    let shape = MarkerShape::new(Color::WHITE).with_circle(Vec2::ZERO, 1.0);
    app.register_viewport_marker::<Torch>(shape.clone());
    let preview = preview_of(app.world(), start).unwrap();
    app.world_mut().entity_mut(preview).insert(Torch);
    app.update();
    let shown = |app: &App| {
        let world = app.world();
        let mut marked = world.resource::<MarkedEntities>().entities.iter();
        let index = marked.find(|marked| marked.selects == start)?.shape?;
        Some(world.resource::<RegisteredMarkers>().0[index].1.clone())
    };
    assert_eq!(shown(&app), Some(shape));

    let replaced = MarkerShape::new(Color::BLACK);
    app.register_viewport_marker::<Torch>(replaced.clone());
    app.update();
    assert_eq!(shown(&app), Some(replaced));
    app.world_mut().entity_mut(preview).remove::<Torch>();
    app.update();
    assert_eq!(shown(&app), None);
}

#[test]
fn a_click_on_a_marker_selects_its_entity_before_a_model() {
    let (mut app, _) = marker_app(SCENE);
    let [light, start, model] =
        ["Light", "Start", "Model"].map(|name| find(&mut app, name).unwrap());
    let on_light = screen(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    let on_start = screen(&mut app, Vec3::new(1.5, 0.0, 0.0));
    click(&mut app, on_light + Vec2::X * 8.0);
    assert_eq!(selected(&app), Some(light));
    click(&mut app, on_light + Vec2::Y * 30.0);
    assert_eq!(selected(&app), None);

    click(&mut app, on_light);
    hold_key(&mut app, KeyCode::ControlLeft, ButtonState::Pressed);
    click(&mut app, on_start);
    assert_eq!(all_selected(&app), [light, start]);
    click(&mut app, on_light);
    assert_eq!(all_selected(&app), [start]);
    hold_key(&mut app, KeyCode::ControlLeft, ButtonState::Released);

    let preview = preview_of(app.world(), light).unwrap();
    app.world_mut()
        .entity_mut(preview)
        .insert(Transform::from_xyz(0.0, 0.0, -3.0));
    settle(&mut app);
    click(&mut app, CENTER);
    assert_eq!(selected(&app), Some(light));
    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    click(&mut app, Vec2::new(5.0, 5.0));
    settle(&mut app);
    click(&mut app, CENTER);
    assert_eq!(selected(&app), Some(model));
}

#[test]
fn a_box_selects_the_markers_it_touches() {
    let (mut app, _) = marker_app(SCENE);
    let light = find(&mut app, "Light").unwrap();
    let to = screen(&mut app, Vec3::new(-1.5, 0.0, 0.0)) - Vec2::X * 6.0;
    drag_box(&mut app, Vec2::new(2.0, 290.0), Vec2::new(to.x, 2.0));
    assert_eq!(all_selected(&app), [light]);

    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    app.update();
    drag_box(&mut app, Vec2::new(2.0, 290.0), Vec2::new(to.x, 2.0));
    assert_eq!(all_selected(&app), []);
}

#[test]
fn the_markers_of_locked_entities_are_shown_but_not_selected() {
    let (mut app, _) = marker_app(SCENE);
    let light = find(&mut app, "Light").unwrap();
    let at = screen(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    click(&mut app, at);
    assert_eq!(all_selected(&app), [light]);

    let drawn = lines(&mut app).len();
    app.world_mut().entity_mut(light).insert(InspectorLocked);
    select_all(&mut app, &[]);
    click(&mut app, at);
    assert_eq!(all_selected(&app), []);
    drag_box(&mut app, Vec2::new(2.0, 290.0), Vec2::new(at.x - 6.0, 2.0));
    assert_eq!(all_selected(&app), []);
    assert!(drawn > 0 && !lines(&mut app).is_empty());
}

#[test]
fn a_marker_keeps_its_size_on_the_screen() {
    let (mut app, _) = marker_app(
        "#Room
Transform
Children [
    #Start
    Transform { translation: Vec3 { z: 2.0 } }
]
",
    );
    let width = |app: &mut App| {
        let points = lines(app).into_iter().map(|(place, _)| place);
        let points = points.collect::<Vec<_>>();
        let across = points.iter().map(|place| screen(app, *place).x);
        let (min, max) = across.fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), x| {
            (min.min(x), max.max(x))
        });
        max - min
    };
    let near = width(&mut app);
    assert!((15.0..20.0).contains(&near), "{near}");
    let start = find(&mut app, "Start").unwrap();
    let preview = preview_of(app.world(), start).unwrap();
    app.world_mut()
        .entity_mut(preview)
        .insert(Transform::from_xyz(0.0, 0.0, -30.0));
    settle(&mut app);
    let far = width(&mut app);
    assert!((near - far).abs() < 0.1, "{near} {far}");
}

#[test]
fn an_entity_without_a_size_has_a_marker() {
    let (mut app, _) = marker_app(
        "#Room
Transform
Children [
    #Spot
    SpotLight
    Transform { scale: Vec3 { x: 0.0, y: 0.0, z: 0.0 } }
]
",
    );
    let spot = find(&mut app, "Spot").unwrap();
    click(&mut app, CENTER);
    assert_eq!(selected(&app), Some(spot));
    assert!(!lines(&mut app).is_empty());
}

#[test]
fn an_orthographic_camera_shows_markers_between_its_planes() {
    let (mut app, _) = marker_app(SCENE);
    let light = find(&mut app, "Light").unwrap();
    let camera = viewport_camera(&mut app);
    app.world_mut()
        .entity_mut(camera)
        .insert(Projection::Orthographic(OrthographicProjection {
            scale: 0.02,
            ..OrthographicProjection::default_3d()
        }));
    settle(&mut app);
    let at = screen(&mut app, Vec3::new(-1.5, 0.0, 0.0));
    click(&mut app, at + Vec2::X * 8.0);
    assert_eq!(selected(&app), Some(light));

    let preview = preview_of(app.world(), light).unwrap();
    app.world_mut()
        .entity_mut(preview)
        .insert(Transform::from_xyz(-1.5, 0.0, 30_000.0));
    settle(&mut app);
    click(&mut app, at);
    assert_eq!(selected(&app), None);
}

#[test]
fn the_marker_of_a_selected_entity_has_another_color() {
    let (mut app, _) = marker_app(SCENE);
    let accent = bevy_color::LinearRgba::from(bevy_feathers::palette::ACCENT);
    let selected = |app: &mut App| {
        let lines = lines(app).into_iter();
        lines.filter(|(_, color)| *color == accent).count()
    };
    assert_eq!(selected(&mut app), 0);
    let light = find(&mut app, "Light").unwrap();
    select(&mut app, light);
    let one = selected(&mut app);
    assert!(one > 0);
    let inner = find(&mut app, "Inner").unwrap();
    select_all(&mut app, &[light, inner]);
    assert_eq!(selected(&mut app), 2 * one);
}

#[test]
fn the_markers_are_drawn_again_only_after_a_change() {
    let (mut app, _) = marker_app(SCENE);
    let seen = |app: &mut App| {
        let drawing = single::<With<MarkerLines>>(app);
        let world = app.world();
        world
            .entity(drawing)
            .get_ref::<MarkerLines>()
            .unwrap()
            .last_changed()
    };
    let first = seen(&mut app);
    settle(&mut app);
    assert_eq!(seen(&mut app), first);
    let light = find(&mut app, "Light").unwrap();
    let preview = preview_of(app.world(), light).unwrap();
    app.world_mut()
        .get_mut::<Transform>(preview)
        .unwrap()
        .translation
        .y = 1.0;
    app.update();
    assert_ne!(seen(&mut app), first);
}

#[test]
fn markers_come_and_go_with_the_viewport_the_toggle_and_the_scene() {
    let (mut app, root) = marker_app(SCENE);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 1);
    assert!(!lines(&mut app).is_empty());
    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 0);
    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 1);

    set_mode(&mut app, InspectorMode::Preview);
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 0);
    set_mode(&mut app, InspectorMode::Edit);
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 1);

    assert!(app.world().get::<SceneDocument>(root).is_some());
    app.world_mut().despawn(root);
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 0);
}

#[test]
fn another_camera_of_the_editor_shows_markers_only_if_it_asks_for_them() {
    let (mut app, _) = marker_app(SCENE);
    let transform = Transform::from_xyz(0.0, 0.0, 5.0);
    let camera = app
        .world_mut()
        .spawn((Camera3d::default(), InspectorUi, LightLayer(99), transform))
        .id();
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 1);

    app.world_mut().entity_mut(camera).insert(ShowMarkers);
    app.world_mut().run_operation::<ToggleOverlays>().unwrap();
    settle(&mut app);
    let drawing = single::<With<MarkerLines>>(&mut app);
    let layers = app.world().get::<RenderLayers>(drawing).unwrap();
    assert_eq!(*layers, RenderLayers::none().with(99));
    app.world_mut().despawn(camera);
    settle(&mut app);
    assert_eq!(count::<With<MarkerLines>>(&mut app), 0);
}

#[cfg(feature = "bevy_settings")]
#[test]
fn the_grid_and_the_overlays_are_saved_with_the_settings_of_the_editor() {
    use bevy_settings::ReflectSettingsGroup;

    let app = viewport_app();
    let registry = app.world().resource::<AppTypeRegistry>().read();
    for (ty, name) in [
        (TypeId::of::<EditorGrid>(), "grid"),
        (TypeId::of::<EditorOverlays>(), "overlays"),
    ] {
        let group = registry.get_type_data::<ReflectSettingsGroup>(ty).unwrap();
        assert_eq!(group.settings_group_name(), name);
        assert_eq!(group.settings_source(), Some("editor"));
    }
}
