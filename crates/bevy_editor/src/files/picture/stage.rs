use alloc::{collections::BTreeSet, string::String, vec::Vec};
use core::time::Duration;

use bevy_asset::{Assets, Handle};
use bevy_camera::{
    primitives::Aabb,
    visibility::{RenderLayers, Visibility},
    Camera, Camera3d, ClearColorConfig, Exposure, PerspectiveProjection, Projection, RenderTarget,
};
use bevy_color::Color;
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_inspector::entity_tree::InspectorUi;
use bevy_light::{AmbientLight, DirectionalLight};
use bevy_log::warn;
use bevy_math::{ops, Vec3};
use bevy_picking::Pickable;
use bevy_platform::time::Instant;
use bevy_render::{
    render_resource::TextureFormat,
    view::{
        screenshot::{Screenshot, ScreenshotCaptured},
        Tonemapping,
    },
};
use bevy_tasks::{futures::check_ready, AsyncComputeTaskPool, Task};
use bevy_transform::components::{GlobalTransform, Transform};
use bevy_ui::UiGlobalTransform;

use super::{
    cache::{self, Stamp},
    shrink::{cut_out, DRAWN_SIZE},
    to_image, FilePicture, PictureNode, PictureProgress, PictureStage, PictureState, Pictures,
};
use crate::{files::FileTypes, pipelines::WaitingPipelines, viewport::bounds};

/// How many pictures are made at the same time.
const MOST_STAGES: usize = 6;
/// The first of the render layers of the pictures. Each stage has its own.
const LAYERS: usize = 192;
/// How long a file has to be in view before its picture is made.
const VIEW_TIME: Duration = Duration::from_millis(120);
/// The time after which a picture that is not finished is given up.
const LIMIT: Duration = Duration::from_secs(60);
/// The most time that one frame counts for [`LIMIT`]. While the window is hidden, frames can be far
/// apart.
const LONGEST_FRAME: Duration = Duration::from_millis(100);
/// How long the renderer can prepare the same pipelines until pictures are drawn without them. One that
/// misses a shader is never ready.
pub(super) const PATIENCE: Duration = Duration::from_secs(10);
/// For how many frames in a row the renderer has to be ready before a picture is taken. Meshes and
/// materials reach it some frames after they are loaded.
const SETTLED_FRAMES: u32 = 4;

/// Where the camera is, seen from the middle of the model.
const VIEW: Vec3 = Vec3::new(0.62, 0.5, 1.0);
const FIELD_OF_VIEW: f32 = 0.45;
const EXPOSURE: Exposure = Exposure { ev100: 0.0 };
/// The light of a picture, as where it comes from, its color and its strength.
const LIGHTS: [(Vec3, Color, f32); 2] = [
    (
        Vec3::new(-0.35, 1.0, 0.75),
        Color::srgb(1.0, 0.98, 0.94),
        3.9,
    ),
    (
        Vec3::new(1.0, 0.15, -0.35),
        Color::srgb(0.75, 0.86, 1.0),
        2.6,
    ),
];
const AMBIENT: f32 = 0.6;

/// The root of what a picture shows.
#[derive(Component)]
pub(in crate::files) struct Stage {
    path: String,
    stamp: Stamp,
    picture: FilePicture,
    slot: usize,
    camera: Entity,
    target: Handle<Image>,
    progress: Progress,
    took: Duration,
}

#[derive(Clone, Copy, PartialEq)]
enum Progress {
    Loading,
    Drawing { frames: u32, settled: u32 },
    Capturing,
}

#[derive(Component)]
pub(in crate::files) struct StageLight;

#[derive(Default)]
pub(super) struct Stages {
    last_frame: Option<Instant>,
    /// How many pipelines are not ready, and since when.
    waiting: Option<(usize, Instant)>,
    /// How many of them are not waited for.
    stuck: usize,
    /// The pictures that are cut out and written in the background.
    finishing: Vec<(String, Stamp, Task<Option<Image>>)>,
}

impl Stages {
    /// Whether a picture could miss something as `count` pipelines are not ready.
    fn has_to_wait(&mut self, count: usize, now: Instant, patience: Duration) -> bool {
        self.stuck = self.stuck.min(count);
        match self.waiting {
            Some((known, since)) if known == count => {
                if now - since >= patience {
                    self.stuck = count;
                }
            }
            _ => self.waiting = Some((count, now)),
        }
        count > self.stuck
    }
}

/// Draws the pictures that are wanted, a few at a time.
pub(in crate::files) fn make_pictures(
    world: &mut World,
    nodes: &mut QueryState<(&PictureNode, Option<&UiGlobalTransform>)>,
    stages: &mut QueryState<(Entity, &Stage)>,
) {
    let now = Instant::now();
    let waiting = world.get_resource::<WaitingPipelines>();
    let waiting = waiting.map(WaitingPipelines::count);
    let mut pictures = world.resource_mut::<Pictures>();
    let last = pictures.stages.last_frame.replace(now).unwrap_or(now);
    let frame = (now - last).min(LONGEST_FRAME);
    let patience = pictures.patience;
    let has_to_wait =
        waiting.is_some_and(|count| pictures.stages.has_to_wait(count, now, patience));
    keep_finished(world);

    let mut paths = BTreeSet::new();
    let mut wanted = Vec::new();
    for (node, place) in nodes.iter(world) {
        paths.insert(node.path.clone());
        if let PictureState::Wanted(stamp, since) = node.state {
            let place = place.map(|place| place.translation).unwrap_or_default();
            wanted.push((place, node.path.clone(), stamp, since));
        }
    }
    let running = stages.iter(world).map(|(root, stage)| {
        let is_outdated = wanted
            .iter()
            .any(|(_, path, stamp, _)| *path == stage.path && *stamp != stage.stamp);
        let is_wanted = paths.contains(&stage.path) && !is_outdated;
        (root, stage.path.clone(), stage.slot, is_wanted)
    });
    let running = running.collect::<Vec<_>>();
    for (root, _, _, is_wanted) in &running {
        if *is_wanted {
            step(world, *root, frame, has_to_wait);
        } else {
            world.entity_mut(*root).despawn();
        }
    }

    wanted.sort_by(|(a, ..), (b, ..)| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let pictures = world.resource::<Pictures>();
    let finishing = &pictures.stages.finishing;
    let next = wanted.into_iter().find(|(_, path, stamp, since)| {
        let known = pictures.known.get(path);
        let delay = known.map_or(VIEW_TIME, |_| VIEW_TIME.max(pictures.settled_age));
        now - *since >= delay
            && known.is_none_or(|known| known.stamp != *stamp)
            && !running.iter().any(|(_, running, ..)| running == path)
            && !finishing.iter().any(|(finishing, ..)| finishing == path)
    });
    let slot = (0..MOST_STAGES).find(|slot| running.iter().all(|(_, _, used, _)| used != slot));
    if let (Some((_, path, stamp, _)), Some(slot), Some(_)) = (&next, slot, waiting) {
        set_stage(world, path, *stamp, slot);
    } else if next.is_none() && running.iter().all(|(.., is_wanted)| !is_wanted) {
        let mut lights = world.query_filtered::<Entity, With<StageLight>>();
        for light in lights.iter(world).collect::<Vec<_>>() {
            world.entity_mut(light).despawn();
        }
    }
}

fn keep_finished(world: &mut World) {
    let mut pictures = world.resource_mut::<Pictures>();
    let mut finished = Vec::new();
    pictures.stages.finishing.retain_mut(|(path, stamp, task)| {
        let image = check_ready(task);
        let is_running = image.is_none();
        finished.extend(image.map(|image| (core::mem::take(path), *stamp, image)));
        is_running
    });
    for (path, stamp, image) in finished {
        let image = image.map(|image| world.resource_mut::<Assets<Image>>().add(image));
        world.resource_mut::<Pictures>().keep(path, stamp, image);
    }
}

fn set_stage(world: &mut World, path: &str, stamp: Stamp, slot: usize) {
    let types = world.resource::<FileTypes>();
    let Some(picture) = types.of(path).and_then(|(_, ty)| ty.picture()).cloned() else {
        return;
    };
    let mut lights = world.query_filtered::<(), With<StageLight>>();
    if lights.iter(world).next().is_none() {
        let layers = (LAYERS..LAYERS + MOST_STAGES).collect::<RenderLayers>();
        for (from, color, illuminance) in LIGHTS {
            world.spawn((
                Name::new("Picture Light"),
                StageLight,
                InspectorUi,
                DirectionalLight {
                    color,
                    illuminance,
                    ..Default::default()
                },
                Transform::from_translation(from).looking_at(Vec3::ZERO, Vec3::Y),
                layers.clone(),
            ));
        }
    }
    let format = TextureFormat::Rgba8UnormSrgb;
    let target = Image::new_target_texture(DRAWN_SIZE.x, DRAWN_SIZE.y, format, None);
    let target = world.resource_mut::<Assets<Image>>().add(target);
    let camera = world
        .spawn((
            Name::new("Picture Camera"),
            InspectorUi,
            Camera3d::default(),
            Camera {
                order: isize::MIN + slot as isize,
                is_active: false,
                clear_color: ClearColorConfig::Custom(Color::NONE),
                ..Default::default()
            },
            RenderTarget::Image(target.clone().into()),
            RenderLayers::none().with(LAYERS + slot),
            Tonemapping::Linear,
            EXPOSURE,
            AmbientLight {
                brightness: AMBIENT,
                ..Default::default()
            },
        ))
        .id();
    world
        .spawn((
            Name::new("Picture"),
            Stage {
                path: path.into(),
                stamp,
                picture,
                slot,
                camera,
                target,
                progress: Progress::Loading,
                took: Duration::ZERO,
            },
            InspectorUi,
            Transform::default(),
            Visibility::Hidden,
        ))
        .add_child(camera);
}

fn step(world: &mut World, root: Entity, frame: Duration, has_to_wait: bool) {
    let mut stage = world.get_mut::<Stage>(root).unwrap();
    stage.took += frame;
    if stage.took > LIMIT {
        warn!("The picture of {} took too long", stage.path);
        give_up(world, root);
        return;
    }
    let (slot, camera, progress) = (stage.slot, stage.camera, stage.progress);
    match progress {
        Progress::Loading => {
            let show = stage.picture.show.clone();
            let path = stage.path.clone();
            let progress = show(world, &PictureStage { path, root });
            if world.get::<Stage>(root).is_none() {
                return;
            }
            isolate(world, root, slot);
            match progress {
                PictureProgress::Loading => {}
                PictureProgress::Nothing => give_up(world, root),
                PictureProgress::Ready => {
                    world.entity_mut(root).insert(Visibility::Visible);
                    world.get_mut::<Stage>(root).unwrap().progress = Progress::Drawing {
                        frames: 0,
                        settled: 0,
                    };
                }
            }
        }
        Progress::Drawing { frames, settled } => {
            let parts = isolate(world, root, slot);
            let view = find_view(&corners(world, &parts));
            if view.is_none() && frames >= SETTLED_FRAMES {
                give_up(world, root);
                return;
            }
            let is_ready = view.is_some() && !has_to_wait;
            if let Some((transform, projection)) = view {
                let Ok(mut camera) = world.get_entity_mut(camera) else {
                    give_up(world, root);
                    return;
                };
                camera.insert((transform, Projection::Perspective(projection)));
                camera.get_mut::<Camera>().unwrap().is_active = true;
            }
            let mut progress = Progress::Drawing {
                frames: frames + 1,
                settled: if is_ready { settled + 1 } else { 0 },
            };
            if settled >= SETTLED_FRAMES && is_ready {
                capture(world, root);
                progress = Progress::Capturing;
            }
            world.get_mut::<Stage>(root).unwrap().progress = progress;
        }
        Progress::Capturing => {}
    }
}

fn give_up(world: &mut World, root: Entity) {
    if let Some(stage) = world.entity_mut(root).take::<Stage>() {
        let mut pictures = world.resource_mut::<Pictures>();
        pictures.keep(stage.path, stage.stamp, None);
    }
    world.entity_mut(root).despawn();
}

/// Lets only the camera of the stage see what is below `root`, which is returned.
fn isolate(world: &mut World, root: Entity, slot: usize) -> Vec<Entity> {
    let layers = RenderLayers::none().with(LAYERS + slot);
    let mut parts = Vec::new();
    let mut waiting = Vec::from([root]);
    while let Some(entity) = waiting.pop() {
        parts.push(entity);
        waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        if world.get::<RenderLayers>(entity) != Some(&layers) {
            world
                .entity_mut(entity)
                .insert((layers.clone(), InspectorUi, Pickable::IGNORE));
        }
    }
    parts
}

pub(crate) fn corners(world: &World, parts: &[Entity]) -> Vec<Vec3> {
    let boxes = parts.iter().filter_map(|part| {
        Some((
            world.get::<Aabb>(*part)?,
            world.get::<GlobalTransform>(*part)?,
        ))
    });
    boxes
        .flat_map(|(aabb, transform)| bounds::corners(aabb, transform))
        .collect()
}

/// Where the camera has to be to see all `corners`. `None` if they are all at the same point.
pub(super) fn find_view(corners: &[Vec3]) -> Option<(Transform, PerspectiveProjection)> {
    let rotation = Transform::from_translation(VIEW)
        .looking_at(Vec3::ZERO, Vec3::Y)
        .rotation;
    let into_view = rotation.inverse();
    let mut seen = corners.iter().map(|corner| into_view * *corner);
    let first = seen.next()?;
    let (min, max) = seen.fold((first, first), |(min, max), corner| {
        (min.min(corner), max.max(corner))
    });
    let (middle, size) = ((min + max) / 2.0, max - min);
    if !size.is_finite() || size.max_element() <= 0.0 {
        return None;
    }
    let aspect_ratio = DRAWN_SIZE.x as f32 / DRAWN_SIZE.y as f32;
    let up = ops::tan(FIELD_OF_VIEW / 2.0);
    let distance = corners.iter().map(|corner| {
        let corner = into_view * *corner - middle;
        let across = (corner.x.abs() / aspect_ratio).max(corner.y.abs());
        across / up + corner.z
    });
    let distance = distance.fold(0.0, f32::max) * 1.02;
    let depth = size.max_element();
    let projection = PerspectiveProjection {
        fov: FIELD_OF_VIEW,
        aspect_ratio,
        near: (distance - size.z).max(depth * 0.01),
        far: distance + 2.0 * depth,
        ..Default::default()
    };
    let place = rotation * (middle + Vec3::Z * distance);
    Some((
        Transform {
            translation: place,
            rotation,
            ..Default::default()
        },
        projection,
    ))
}

fn capture(world: &mut World, root: Entity) {
    let target = world.get::<Stage>(root).unwrap().target.clone();
    world
        .spawn((Screenshot::image(target), InspectorUi, ChildOf(root)))
        .observe(
            move |captured: On<ScreenshotCaptured>, mut commands: Commands| {
                let drawn = captured.image.clone();
                commands.queue(move |world: &mut World| finish(world, root, drawn));
            },
        );
}

fn finish(world: &mut World, root: Entity, drawn: Image) {
    let Some(stage) = world
        .get_entity_mut(root)
        .ok()
        .and_then(|mut root| root.take::<Stage>())
    else {
        return;
    };
    world.entity_mut(root).despawn();
    let Stage { path, stamp, .. } = stage;
    let mut pictures = world.resource_mut::<Pictures>();
    let folder = pictures.folder.clone();
    let file = path.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let picture = cut_out(drawn)?;
        if let Some(folder) = folder
            && let Err(error) = cache::write(&folder, &file, stamp, &picture)
        {
            bevy_log::warn_once!("Pictures of files cannot be kept: {error}");
        }
        Some(to_image(picture))
    });
    pictures.stages.finishing.push((path, stamp, task));
}
