use alloc::{format, string::ToString, sync::Arc, vec::Vec};
use core::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use std::fs;

use bevy_app::{App, Update};
use bevy_asset::{AssetApp, AssetServer, Assets, RenderAssetUsages};
use bevy_camera::{
    primitives::Aabb, visibility::RenderLayers, Camera, CameraProjection, RenderTarget,
};
use bevy_ecs::prelude::*;
use bevy_feathers::display::SvgIcon;
use bevy_gizmos::transform_gizmo::ShowTransformGizmo;
use bevy_image::Image;
use bevy_inspector::entity_tree::InspectorUi;
use bevy_light::{DirectionalLight, PointLight};
use bevy_math::{UVec2, Vec3};
use bevy_mesh::{skinning::SkinnedMesh, Mesh, Mesh3d};
use bevy_pbr::{MeshMaterial3d, StandardMaterial};
use bevy_render::{
    render_resource::{Extent3d, TextureDimension, TextureFormat},
    view::screenshot::{Screenshot, ScreenshotCaptured},
};
use bevy_shape::Cuboid;
use bevy_transform::components::Transform;
use bevy_ui::widget::ImageNode;
use bevy_world_serialization::WorldAsset;
use image::{Rgba, RgbaImage};

use super::{
    cache::{look_up, read, tidy, write},
    model::{files_of_model, LoadedModel},
    shrink::{cut_out, DRAWN_SIZE, SIZE},
    stage::{find_view, Stage},
    *,
};
use crate::{
    files::{
        tests::{change_files, files_app, open, tile, wait_until, TestFolder},
        FileType, FileTypeAppExt,
    },
    pipelines::WaitingPipelines,
    tests::{descendants, text_under},
};

fn picture_of(color: [u8; 4]) -> RgbaImage {
    RgbaImage::from_pixel(SIZE.x, SIZE.y, Rgba(color))
}

fn stamp(folder: &TestFolder, version: u32) -> Stamp {
    let used = [folder.0.join("rock.bin")];
    let sources = look_up(&folder.0.join("rock.gltf"), &used, version);
    sources.unwrap().stamp
}

#[test]
fn a_kept_picture_is_used_until_its_files_change() {
    let folder = TestFolder::new(&["rock.gltf"]);
    let pictures = folder.0.join("pictures");
    let first = stamp(&folder, 0);
    let picture = picture_of([200, 100, 50, 255]);
    write(&pictures, "rock.gltf", first, &picture).unwrap();
    assert_eq!(read(&pictures, "rock.gltf", first), Some(picture));
    assert_eq!(read(&pictures, "tree.gltf", first), None);
    assert_eq!(stamp(&folder, 0), first);
    assert_ne!(stamp(&folder, 1), first);

    folder.write("rock.bin", "123");
    let second = stamp(&folder, 0);
    assert_ne!(second, first);
    assert_eq!(read(&pictures, "rock.gltf", second), None);
    folder.write("rock.gltf", "{}");
    assert_ne!(stamp(&folder, 0), second);

    write(&pictures, "rock.gltf", second, &picture_of([0; 4])).unwrap();
    assert_eq!(fs::read_dir(&pictures).unwrap().count(), 1);
    assert!(look_up(&folder.0.join("tree.gltf"), &[], 0).is_none());
}

#[test]
fn a_broken_picture_is_not_used() {
    let folder = TestFolder::new(&[]);
    let kept = |bytes: Option<&[u8]>| {
        write(&folder.0, "rock.glb", 7, &picture_of([9, 9, 9, 255])).unwrap();
        let file = fs::read_dir(&folder.0).unwrap().next().unwrap().unwrap();
        let mut whole = fs::read(file.path()).unwrap();
        match bytes {
            Some(bytes) => whole = bytes.to_vec(),
            None => {
                let middle = whole.len() / 2;
                whole.drain(middle - 20..middle);
            }
        }
        fs::write(file.path(), whole).unwrap();
        read(&folder.0, "rock.glb", 7).is_some()
    };
    assert!(!kept(None));
    assert!(!kept(Some(&[])));
    assert!(!kept(Some(&[1, 2, 3])));
    assert!(!kept(Some(&7_u64.to_le_bytes())));

    write(&folder.0, "rock.glb", 7, &RgbaImage::new(3, 3)).unwrap();
    assert_eq!(read(&folder.0, "rock.glb", 7), None);
}

fn set_modified(file: &Path, time: std::time::SystemTime) {
    let file = fs::File::options().write(true).open(file).unwrap();
    file.set_modified(time).unwrap();
}

#[test]
fn the_oldest_pictures_are_removed() {
    let folder = TestFolder::new(&["notes.txt"]);
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    for count in 0..5 {
        write(&folder.0, &format!("{count}.glb"), 1, &picture_of([0; 4])).unwrap();
        if count == 0 {
            let first = fs::read_dir(&folder.0).unwrap().flatten();
            let mut first = first.filter(|file| file.path().extension().unwrap() == "png");
            set_modified(&first.next().unwrap().path(), old);
        }
    }
    let [left, now] = [1, 2].map(|id| format!("0123456789abcdef.{id}.part"));
    folder.write(&left, "");
    set_modified(&folder.0.join(&left), old);
    folder.write(&now, "");
    for other in [
        "photo.png",
        "0123456789abcdefg.png",
        "0123456789abcdeg.png",
        "other.part",
    ] {
        folder.write(other, "");
        set_modified(&folder.0.join(other), old);
    }
    tidy(&folder.0, 4);
    let is_kept = |count| read(&folder.0, &format!("{count}.glb"), 1).is_some();
    assert_eq!(
        [0, 1, 2, 3, 4].map(is_kept),
        [false, true, true, true, true]
    );
    assert!(folder.0.join("notes.txt").exists());
    assert!(folder.0.join(now).exists());
    assert!(!folder.0.join(left).exists());
    tidy(&folder.0, 0);
    assert!(!is_kept(4));
    for other in ["photo.png", "0123456789abcdefg.png", "other.part"] {
        assert!(folder.0.join(other).exists());
    }
    tidy(&folder.0.join("nothing"), 0);
}

#[test]
fn the_files_that_a_model_uses_are_found() {
    let json = r#"{"buffers":[{"uri":"rock%20one.bin"},{"uri":"data:;base64,AA=="},{}],
        "images":[{"uri":"../textures/100%.png"},{"uri":"/wall.png"},{"uri":"other://wall.png"},{"bufferView":1}]}"#;
    let folder = TestFolder::new(&["broken.gltf", "broken.glb"]);
    folder.write("models/rock.gltf", json);
    let length = (json.len() as u32).to_le_bytes();
    let header = [
        b"glTF".as_slice(),
        &[2, 0, 0, 0, 0, 0, 0, 0],
        &length,
        b"JSON",
    ];
    let binary = [header.concat().as_slice(), json.as_bytes(), b"more"].concat();
    fs::write(folder.0.join("models/rock.glb"), binary).unwrap();

    let models = folder.0.join("models");
    let used = [
        models.join("rock one.bin"),
        folder.0.join("textures/100%.png"),
        folder.0.join("wall.png"),
    ];
    assert_eq!(files_of_model(&folder.0, "models/rock.gltf"), used);
    assert_eq!(files_of_model(&folder.0, "models/rock.glb"), used);
    for none in ["broken.gltf", "broken.glb", "missing.gltf"] {
        assert!(files_of_model(&folder.0, none).is_empty());
    }
}

fn drawn(pixel: impl Fn(UVec2) -> [u8; 4]) -> Image {
    let size = Extent3d {
        width: DRAWN_SIZE.x,
        height: DRAWN_SIZE.y,
        ..Default::default()
    };
    let pixels = (0..DRAWN_SIZE.y)
        .flat_map(|y| (0..DRAWN_SIZE.x).map(move |x| UVec2::new(x, y)))
        .flat_map(pixel)
        .collect();
    Image::new(
        size,
        TextureDimension::D2,
        pixels,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

#[test]
fn what_is_drawn_is_cut_out_and_fitted() {
    let is_in = |at: UVec2| (100..300).contains(&at.x) && (200..220).contains(&at.y);
    let picture = cut_out(drawn(|at| match is_in(at) {
        true => [200, 100, 50, 255],
        false => [0; 4],
    }));
    let picture = picture.unwrap();
    assert_eq!((picture.width(), picture.height()), (SIZE.x, SIZE.y));
    assert_eq!(
        picture.get_pixel(SIZE.x / 2, SIZE.y / 2).0,
        [200, 100, 50, 255]
    );
    assert_eq!(picture.get_pixel(4, SIZE.y / 2).0, [200, 100, 50, 255]);
    assert_eq!(picture.get_pixel(3, SIZE.y / 2).0, [0; 4]);
    assert_eq!(picture.get_pixel(SIZE.x / 2, SIZE.y / 4).0, [0; 4]);

    let half = cut_out(drawn(|_| [148, 0, 0, 128])).unwrap();
    let Rgba([red, _, _, alpha]) = *half.get_pixel(SIZE.x / 2, SIZE.y / 2);
    assert_eq!(alpha, 128);
    assert!((198..204).contains(&red), "{red}");
    assert_eq!(cut_out(drawn(|_| [0; 4])), None);
    let points = drawn(|at| match at % 100 {
        UVec2::ZERO => [255; 4],
        _ => [0; 4],
    });
    assert_eq!(cut_out(points), None);
    assert!(cut_out(drawn(|at| [u8::from(at.y == 90) * 255; 4])).is_some());
}

#[test]
fn the_camera_sees_the_whole_model() {
    let around = |middle: Vec3, half: Vec3| {
        [-1.0, 1.0].into_iter().flat_map(move |x| {
            [-1.0, 1.0]
                .into_iter()
                .flat_map(move |y| [-1.0, 1.0].map(|z| middle + half * Vec3::new(x, y, z)))
        })
    };
    for (middle, half) in [
        (Vec3::ZERO, Vec3::ONE),
        (Vec3::new(500.0, 20.0, -90.0), Vec3::new(0.01, 0.3, 0.02)),
        (Vec3::Y, Vec3::new(4000.0, 0.0, 900.0)),
        (Vec3::NEG_ONE, Vec3::new(0.0, 0.0, 2.0)),
        (Vec3::ZERO, Vec3::splat(1.0e-12)),
        (Vec3::ZERO, Vec3::splat(1.0e12)),
    ] {
        let corners = around(middle, half).collect::<Vec<_>>();
        let (transform, projection) = find_view(&corners).unwrap();
        let clip_from_view = projection.get_clip_from_view();
        let into_view = transform.to_matrix().inverse();
        let mut widest = 0.0_f32;
        for corner in corners {
            let at = clip_from_view.project_point3(into_view.transform_point3(corner));
            widest = widest.max(at.x.abs()).max(at.y.abs());
            assert!(at.z > 0.0 && at.z < 1.0, "{middle} {half}: {at}");
        }
        assert!((0.6..=1.0).contains(&widest), "{middle} {half}: {widest}");
    }
    assert!(find_view(&[]).is_none());
    assert!(find_view(&[Vec3::ONE; 8]).is_none());
    assert!(find_view(&[Vec3::ONE, Vec3::NAN]).is_none());
}

#[derive(Resource, Clone, Default)]
struct Calls(Arc<AtomicU32>);

impl Calls {
    fn take(&self) -> u32 {
        self.0.swap(0, Ordering::Relaxed)
    }
}

fn answer_screenshots(added: Query<Entity, Added<Screenshot>>, mut commands: Commands) {
    for entity in &added {
        let image = drawn(|_| [90, 90, 90, 255]);
        commands.trigger(ScreenshotCaptured { entity, image });
    }
}

/// An app with a file type whose files show a box, or nothing if there is `none` in them.
fn picture_app(folder: &TestFolder, calls: &Calls) -> App {
    let calls = calls.clone();
    let root = folder.0.clone();
    let show = move |world: &mut World, stage: &PictureStage| {
        calls.0.fetch_add(1, Ordering::Relaxed);
        if fs::read_to_string(root.join(&stage.path)).unwrap() == "none" {
            return PictureProgress::Nothing;
        }
        let mesh = Mesh::from(Cuboid::new(1.0, 2.0, 3.0));
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        let bounds = Aabb::from_min_max(Vec3::NEG_ONE, Vec3::ONE);
        world.spawn((
            Mesh3d(mesh),
            bounds,
            Transform::default(),
            ChildOf(stage.root),
        ));
        PictureProgress::Ready
    };
    let mut app = files_app(folder, |app| {
        app.init_resource::<WaitingPipelines>()
            .register_file_type(
                "box",
                FileType::new("Box", ["box"]).with_picture(FilePicture::new(show)),
            )
            .add_systems(Update, answer_screenshots);
    });
    let mut pictures = app.world_mut().resource_mut::<Pictures>();
    pictures.folder = Some(folder.0.join(".pictures"));
    pictures.settled_age = Duration::ZERO;
    app
}

#[test]
fn pictures_are_drawn_while_a_pipeline_is_never_ready() {
    let folder = TestFolder::new(&["a.box", "b.box"]);
    let mut app = picture_app(&folder, &Calls::default());
    app.world_mut().resource_mut::<Pictures>().patience = Duration::from_millis(300);
    app.world()
        .resource::<WaitingPipelines>()
        .0
        .store(1, Ordering::Relaxed);
    wait_until(&mut app, |app| {
        shows_picture(app, "a.box") && shows_picture(app, "b.box")
    });
}

#[test]
fn a_replaced_file_is_not_drawn_before_the_asset_server_can_notice_it() {
    let folder = TestFolder::new(&["a.box"]);
    let old = std::time::SystemTime::now() - Duration::from_secs(7200);
    set_modified(&folder.0.join("a.box"), old);
    let mut app = picture_app(&folder, &Calls::default());
    let settled_age = Duration::from_millis(500);
    app.world_mut().resource_mut::<Pictures>().settled_age = settled_age;
    wait_until(&mut app, |app| shows_picture(app, "a.box"));

    folder.write("a.box", "larger");
    set_modified(&folder.0.join("a.box"), old - Duration::from_secs(1));
    wait_until(&mut app, |app| {
        let world = app.world_mut();
        let mut nodes = world.query::<&PictureNode>();
        nodes
            .iter(world)
            .any(|node| matches!(node.state, PictureState::Wanted(..)))
    });
    let start = Instant::now();
    wait_until(&mut app, |app| count::<With<Stage>>(app) == 1);
    assert!(start.elapsed() >= settled_age / 2);
}

#[test]
fn a_picture_that_removes_its_camera_is_given_up() {
    let folder = TestFolder::new(&["a.gone"]);
    let mut app = picture_app(&folder, &Calls::default());
    let show = |world: &mut World, stage: &PictureStage| {
        world.entity_mut(stage.root).despawn_children();
        let bounds = Aabb::from_min_max(Vec3::NEG_ONE, Vec3::ONE);
        world.spawn((bounds, Transform::default(), ChildOf(stage.root)));
        PictureProgress::Ready
    };
    app.register_file_type(
        "gone",
        FileType::new("Gone", ["gone"]).with_picture(FilePicture::new(show)),
    );
    wait_until(&mut app, |app| count::<With<Stage>>(app) == 1);
    wait_until(&mut app, is_done);
    assert!(!shows_picture(&mut app, "a.gone"));
}

#[test]
fn the_lights_go_when_nothing_is_drawn_any_more() {
    let folder = TestFolder::new(&["notes.md"]);
    let mut app = picture_app(&folder, &Calls::default());
    app.world_mut().spawn(StageLight);
    app.update();
    assert_eq!(count::<With<StageLight>>(&mut app), 0);
}

fn shows_picture(app: &mut App, path: &str) -> bool {
    let tile = tile(app, path);
    let world = app.world_mut();
    let mut nodes = world.query::<(&PictureNode, &ChildOf)>();
    let shown = nodes
        .iter(world)
        .find(|(_, parent)| parent.parent() == tile)
        .and_then(|(node, _)| node.shown);
    shown.is_some_and(|(image, _)| world.get::<ImageNode>(image).is_some())
}

fn is_done(app: &mut App) -> bool {
    let world = app.world_mut();
    let mut nodes = world.query::<&PictureNode>();
    let is_done = nodes
        .iter(world)
        .all(|node| matches!(node.state, PictureState::Done));
    is_done && world.query::<&Stage>().iter(world).next().is_none()
}

fn count<F: bevy_ecs::query::QueryFilter>(app: &mut App) -> usize {
    let world = app.world_mut();
    world.query_filtered::<(), F>().iter(world).count()
}

#[test]
fn a_picture_is_drawn_apart_from_the_scene_and_kept() {
    let folder = TestFolder::new(&["boxes/a.box"]);
    let calls = Calls::default();
    let mut app = picture_app(&folder, &calls);
    let scene = "#Room\nTransform\nVisibility::Inherited\n";
    open(&mut app, scene, "room.bsn");
    let lights = count::<With<DirectionalLight>>(&mut app);
    assert_eq!(lights, 1);
    let cameras = count::<With<Camera>>(&mut app);
    let meshes = app.world().resource::<Assets<Mesh>>().len();
    app.world()
        .resource::<WaitingPipelines>()
        .0
        .store(1, Ordering::Relaxed);

    change_files(&mut app, |files| files.open_folder("boxes"));
    wait_until(&mut app, |app| {
        let world = app.world_mut();
        let mut cameras = world.query_filtered::<&Camera, With<bevy_light::AmbientLight>>();
        cameras.iter(world).any(|camera| camera.is_active)
    });
    let world = app.world_mut();
    let root = world.query_filtered::<Entity, With<Stage>>();
    let root = { root }.single(world).unwrap();
    let parts = world.get::<Children>(root).unwrap().to_vec();
    assert_eq!(parts.len(), 2);
    let layers = world.get::<RenderLayers>(root).unwrap().clone();
    for part in parts.into_iter().chain([root]) {
        assert!(world.entity(part).contains::<InspectorUi>());
        assert_eq!(world.get::<RenderLayers>(part), Some(&layers));
    }
    let mut others = world.query::<(&Camera, &RenderTarget, &RenderLayers)>();
    let seeing = others
        .iter(world)
        .filter(|(.., seen)| seen.intersects(&layers));
    assert_eq!(seeing.count(), 1);
    let mut with_handles = world.query_filtered::<(), With<ShowTransformGizmo>>();
    assert_eq!(with_handles.iter(world).count(), 0);
    let mut lights = world.query::<(&DirectionalLight, &RenderLayers)>();
    let of_picture = lights
        .iter(world)
        .filter(|(_, lit)| lit.intersects(&layers));
    assert_eq!(of_picture.count(), 2);
    assert_eq!(count::<With<DirectionalLight>>(&mut app), 3);
    assert!(!shows_picture(&mut app, "boxes/a.box"));

    app.world()
        .resource::<WaitingPipelines>()
        .0
        .store(0, Ordering::Relaxed);
    wait_until(&mut app, is_done);
    assert!(shows_picture(&mut app, "boxes/a.box"));
    app.update();
    assert_eq!(calls.take(), 1);
    assert_eq!(count::<With<DirectionalLight>>(&mut app), 1);
    assert_eq!(count::<With<Camera>>(&mut app), cameras);
    assert_eq!(count::<With<Screenshot>>(&mut app), 0);
    assert_eq!(app.world().resource::<Assets<Mesh>>().len(), meshes);

    let mut app = picture_app(&folder, &calls);
    change_files(&mut app, |files| files.open_folder("boxes"));
    wait_until(&mut app, |app| shows_picture(app, "boxes/a.box"));
    assert_eq!(calls.take(), 0);

    folder.write("boxes/a.box", "larger");
    wait_until(&mut app, |_| calls.0.load(Ordering::Relaxed) == 1);
    wait_until(&mut app, is_done);
    assert!(shows_picture(&mut app, "boxes/a.box"));
}

#[test]
fn a_picture_is_given_up_when_its_file_is_out_of_view() {
    let folder = TestFolder::new(&["boxes/a.box", "boxes/b.box", "notes.md"]);
    let calls = Calls::default();
    let mut app = picture_app(&folder, &calls);
    let meshes = app.world().resource::<Assets<Mesh>>().len();
    let images = app.world().resource::<Assets<Image>>().len();
    app.world()
        .resource::<WaitingPipelines>()
        .0
        .store(1, Ordering::Relaxed);
    change_files(&mut app, |files| files.open_folder("boxes"));
    wait_until(&mut app, |app| count::<With<Stage>>(app) == 2);
    change_files(&mut app, |files| files.open_folder(""));
    wait_until(&mut app, |app| {
        count::<With<Stage>>(app) == 0 && count::<With<DirectionalLight>>(app) == 0
    });
    assert_eq!(app.world().resource::<Assets<Mesh>>().len(), meshes);
    assert_eq!(app.world().resource::<Assets<Image>>().len(), images);
    assert!(!folder.0.join(".pictures").exists());
}

#[test]
fn a_file_without_a_picture_keeps_its_symbol_and_is_tried_once() {
    let folder = TestFolder::new(&["broken.glb"]);
    folder.write("empty.box", "none");
    let calls = Calls::default();
    let mut app = picture_app(&folder, &calls);
    wait_until(&mut app, is_done);
    for _ in 0..50 {
        app.update();
    }
    assert_eq!(calls.take(), 1);
    for path in ["empty.box", "broken.glb"] {
        assert!(!shows_picture(&mut app, path));
    }
    let empty = tile(&mut app, "empty.box");
    assert!(text_under(app.world(), empty).contains("BOX"));
    let broken = tile(&mut app, "broken.glb");
    let parts = descendants(app.world(), broken);
    assert!(parts
        .into_iter()
        .any(|part| app.world().get::<SvgIcon>(part).is_some()));

    folder.write("empty.box", "full");
    wait_until(&mut app, |app| shows_picture(app, "empty.box"));
    assert_eq!(calls.take(), 1);
    folder.write("empty.box", "none");
    wait_until(&mut app, |app| !shows_picture(app, "empty.box"));
}

#[test]
fn only_the_meshes_of_a_model_are_shown() {
    let folder = TestFolder::new(&[]);
    let mut app = files_app(&folder, |app| {
        app.init_asset::<StandardMaterial>()
            .register_type::<MeshMaterial3d<StandardMaterial>>()
            .register_type::<SkinnedMesh>()
            .register_type::<Mesh3d>()
            .register_type::<PointLight>()
            .register_type::<ChildOf>();
    });
    let mut model = World::new();
    let joint = model.spawn(Transform::from_xyz(1.0, 2.0, 3.0)).id();
    model
        .spawn((Transform::default(), Name::new("Model")))
        .add_child(joint)
        .with_child((
            Transform::default(),
            Mesh3d::default(),
            MeshMaterial3d::<StandardMaterial>::default(),
            SkinnedMesh {
                inverse_bindposes: Default::default(),
                joints: Vec::from([joint]),
            },
        ))
        .with_child((Transform::default(), PointLight::default()));

    let world = app.world_mut();
    let assets = world.resource::<AssetServer>().clone();
    let model = assets.add(WorldAsset::new(model));
    let root = world.spawn(LoadedModel(model)).id();
    let stage = PictureStage {
        path: "model.glb".to_string(),
        root,
    };
    let picture = model_picture();
    wait_until(&mut app, |app| {
        (picture.show)(app.world_mut(), &stage) == PictureProgress::Ready
    });

    let world = app.world_mut();
    let mut meshes =
        world.query_filtered::<(&SkinnedMesh, &ChildOf), With<MeshMaterial3d<StandardMaterial>>>();
    let (skin, parent) = meshes.single(world).unwrap();
    let (joint, parent) = (skin.joints[0], parent.parent());
    assert_eq!(world.get::<Transform>(joint).unwrap().translation.z, 3.0);
    assert_eq!(world.get::<ChildOf>(joint).unwrap().parent(), parent);
    assert_eq!(world.get::<ChildOf>(parent).unwrap().parent(), root);
    assert_eq!(world.get::<Children>(parent).unwrap().len(), 3);
    assert_eq!(count::<With<PointLight>>(&mut app), 0);
}
