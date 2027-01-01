//! Pictures of files that are drawn by the renderer, such as those of models.

mod cache;
mod material;
mod model;
mod shrink;
mod stage;

#[cfg(test)]
mod tests;

pub use material::material_picture;
pub(crate) use material::preview_sphere;
pub use model::model_picture;
pub(crate) use stage::corners;
pub(super) use stage::{make_pictures, StageLight};

use alloc::{
    collections::BTreeMap,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::{fmt, time::Duration};
use std::path::{Path, PathBuf};

use bevy_asset::{Assets, Handle, RenderAssetUsages};
use bevy_ecs::prelude::*;
use bevy_image::Image;
use bevy_picking::Pickable;
use bevy_platform::time::Instant;
use bevy_tasks::{futures::check_ready, AsyncComputeTaskPool, IoTaskPool, Task};
use bevy_ui::{percent, widget::ImageNode, Display, Node};
use image::{DynamicImage, RgbaImage};

use super::{listing::Listing, FileTypes, ProjectFiles};
use cache::Stamp;
use shrink::SIZE;

/// How many pictures are looked up on the disk at the same time.
const MOST_LOOKS: usize = 8;
/// How many pictures stay in memory while their files are not shown.
const MOST_KEPT: usize = 300;
/// Files with more bytes get no picture.
const MOST_BYTES: u64 = 128 * 1024 * 1024;
/// How old a file has to be. A file that changes may not be written to its end, and the asset server
/// needs some time to notice it.
const SETTLED_AGE: Duration = Duration::from_millis(1500);

type Show = Arc<dyn Fn(&mut World, &PictureStage) -> PictureProgress + Send + Sync>;
type UsedFiles = Arc<dyn Fn(&Path, &str) -> Vec<PathBuf> + Send + Sync>;

/// How a picture of a file is made, for [`FileType::with_picture`](super::FileType::with_picture).
///
/// The picture is drawn by a camera and with lights of its own, which see nothing of the scene, and
/// what is drawn can be seen by no other camera. It is made once, while the file is shown, and kept
/// until the file changes.
#[derive(Clone)]
pub struct FilePicture {
    show: Show,
    used_files: Option<UsedFiles>,
    version: u32,
}

/// Where the entities for a picture are spawned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureStage {
    /// The path of the file in the folder of the project.
    pub path: String,
    /// The entity to spawn everything below. It is despawned with all of it when the picture is made or
    /// is not needed any more, and holds the assets of the picture until then.
    pub root: Entity,
}

/// What became of the entities for a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureProgress {
    /// They are not spawned yet.
    Loading,
    /// All of them are spawned and their assets are loaded.
    Ready,
    /// The file has no picture. It keeps its icon or badge until it changes.
    Nothing,
}

impl FilePicture {
    /// `show` spawns what the picture shows, with no camera or light. It is called every frame until it
    /// returns something other than [`PictureProgress::Loading`].
    pub fn new(
        show: impl Fn(&mut World, &PictureStage) -> PictureProgress + Send + Sync + 'static,
    ) -> Self {
        Self {
            show: Arc::new(show),
            used_files: None,
            version: 0,
        }
    }

    /// Makes a new picture also when one of the files changes that `used_files` returns. It is called in
    /// the background with the folder of the project and the path of the file in it.
    pub fn with_used_files(
        mut self,
        used_files: impl Fn(&Path, &str) -> Vec<PathBuf> + Send + Sync + 'static,
    ) -> Self {
        self.used_files = Some(Arc::new(used_files));
        self
    }

    /// Sets a number that has to change when the same file gets another picture than before. Pictures
    /// from the last time the program ran are not used then.
    pub fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }
}

impl fmt::Debug for FilePicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FilePicture")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// A node that shows the picture of a file in place of its `symbol` once there is one.
#[derive(Component)]
pub(super) struct PictureNode {
    path: String,
    symbol: Entity,
    shown: Option<(Entity, Stamp)>,
    state: PictureState,
}

enum PictureState {
    Waiting(Option<Instant>),
    Looking(Task<Look>),
    /// The picture has to be made.
    Wanted(Stamp, Instant),
    Done,
}

impl PictureNode {
    pub(super) fn new(path: &str, symbol: Entity) -> Self {
        Self {
            path: path.to_string(),
            symbol,
            shown: None,
            state: PictureState::Waiting(None),
        }
    }
}

/// What was found out about the picture of a file.
enum Look {
    NoFile,
    TooNew,
    Known,
    Found(Stamp, RgbaImage),
    NoPicture(Stamp),
    Missing(Stamp),
}

struct KnownPicture {
    stamp: Stamp,
    image: Option<Handle<Image>>,
    used: u64,
}

/// The pictures of the files that were shown last.
#[derive(Resource)]
pub(super) struct Pictures {
    folder: Option<PathBuf>,
    known: BTreeMap<String, KnownPicture>,
    /// Counts what was shown.
    uses: u64,
    listing: Option<Arc<Listing>>,
    settled_age: Duration,
    patience: Duration,
    stages: stage::Stages,
}

impl Pictures {
    pub(super) fn new(folder: Option<PathBuf>) -> Self {
        if let Some(folder) = folder.clone()
            && let Some(pool) = IoTaskPool::try_get()
        {
            let tidy = async move { cache::tidy(&folder, cache::MOST_FILES) };
            pool.spawn(tidy).detach();
        }
        Self {
            folder,
            known: BTreeMap::new(),
            uses: 0,
            listing: None,
            settled_age: SETTLED_AGE,
            patience: stage::PATIENCE,
            stages: Default::default(),
        }
    }

    fn keep(&mut self, path: String, stamp: Stamp, image: Option<Handle<Image>>) {
        self.uses += 1;
        let used = self.uses;
        self.known.insert(path, KnownPicture { stamp, image, used });
        let kept = self.known.iter().filter(|(_, known)| known.image.is_some());
        if kept.clone().count() > MOST_KEPT
            && let Some((oldest, _)) = kept.min_by_key(|(_, known)| known.used)
        {
            let oldest = oldest.clone();
            self.known.remove(&oldest);
        }
    }
}

fn to_image(picture: RgbaImage) -> Image {
    Image::from_dynamic(
        DynamicImage::ImageRgba8(picture),
        true,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Finds the picture of the file at `path` in `project`, of which the one with the stamp `known` is there already.
fn look(
    picture: &FilePicture,
    project: &Path,
    path: &str,
    folder: Option<&Path>,
    known: Option<Stamp>,
    settled_age: Duration,
) -> Look {
    let file = project.join(path);
    if !file.is_file() {
        return Look::NoFile;
    }
    let used = picture.used_files.as_ref().map(|used| used(project, path));
    let Some(sources) = cache::look_up(&file, &used.unwrap_or_default(), picture.version) else {
        return Look::NoFile;
    };
    let stamp = sources.stamp;
    if known == Some(stamp) {
        return Look::Known;
    }
    if sources.age < settled_age {
        return Look::TooNew;
    }
    if sources.bytes > MOST_BYTES {
        return Look::NoPicture(stamp);
    }
    match folder.and_then(|folder| cache::read(folder, path, stamp)) {
        Some(picture) => Look::Found(stamp, picture),
        None => Look::Missing(stamp),
    }
}

/// Looks up the pictures of the files that are shown, and again when any file of the project changed.
pub(super) fn show_pictures(
    mut nodes: Query<(Entity, &mut PictureNode)>,
    mut layouts: Query<&mut Node>,
    files: Res<ProjectFiles>,
    types: Res<FileTypes>,
    mut pictures: ResMut<Pictures>,
    mut images: ResMut<Assets<Image>>,
    mut commands: Commands,
) {
    let pictures = &mut *pictures;
    let now = Instant::now();
    let is_same = |listing: &Arc<Listing>| Arc::ptr_eq(listing, &files.listing);
    let is_changed = !pictures.listing.as_ref().is_some_and(is_same);
    if is_changed {
        pictures.listing = Some(files.listing.clone());
    }
    let mut looks = 0;
    for (entity, mut node) in &mut nodes {
        let node = &mut *node;
        if is_changed {
            node.state = PictureState::Waiting(None);
        }
        let look = match &mut node.state {
            PictureState::Looking(task) => check_ready(task),
            _ => None,
        };
        match look {
            Some(Look::Missing(stamp)) => node.state = PictureState::Wanted(stamp, now),
            Some(Look::TooNew) => {
                node.state = PictureState::Waiting(Some(now + pictures.settled_age));
            }
            Some(Look::Found(stamp, picture)) => {
                let image = images.add(to_image(picture));
                pictures.keep(node.path.clone(), stamp, Some(image));
                node.state = PictureState::Done;
            }
            Some(Look::NoPicture(stamp)) => {
                pictures.keep(node.path.clone(), stamp, None);
                node.state = PictureState::Done;
            }
            Some(Look::Known | Look::NoFile) => node.state = PictureState::Done,
            None => {}
        }
        looks += usize::from(matches!(node.state, PictureState::Looking(_)));

        let Some(known) = pictures.known.get_mut(&node.path) else {
            continue;
        };
        if matches!(node.state, PictureState::Wanted(stamp, _) if stamp == known.stamp) {
            node.state = PictureState::Done;
        }
        let is_new = node.shown.is_none_or(|(_, shown)| shown != known.stamp);
        let has_changed = known.image.is_some() || node.shown.is_some();
        if !is_new || !has_changed {
            continue;
        }
        if let Some((shown, _)) = node.shown.take() {
            commands.entity(shown).despawn();
        }
        if let Some(image) = &known.image {
            pictures.uses += 1;
            known.used = pictures.uses;
            node.shown = Some((spawn_image(&mut commands, entity, image), known.stamp));
        }
        if let Ok(mut symbol) = layouts.get_mut(node.symbol) {
            symbol.display = match known.image {
                Some(_) => Display::None,
                None => Display::DEFAULT,
            };
        }
    }
    for (_, mut node) in &mut nodes {
        if looks >= MOST_LOOKS {
            break;
        }
        if !matches!(node.state, PictureState::Waiting(next) if next.is_none_or(|next| now >= next))
        {
            continue;
        }
        let ty = types.of(&node.path).map(|(_, ty)| ty);
        let Some(picture) = ty.and_then(|ty| ty.picture()).cloned() else {
            continue;
        };
        looks += 1;
        let (path, project) = (node.path.clone(), files.folder().to_path_buf());
        let (folder, settled_age) = (pictures.folder.clone(), pictures.settled_age);
        let known = pictures.known.get(&path).map(|known| known.stamp);
        let known = known.or(node.shown.map(|(_, stamp)| stamp));
        let task = AsyncComputeTaskPool::get().spawn(async move {
            look(
                &picture,
                &project,
                &path,
                folder.as_deref(),
                known,
                settled_age,
            )
        });
        node.state = PictureState::Looking(task);
    }
}

fn spawn_image(commands: &mut Commands, parent: Entity, image: &Handle<Image>) -> Entity {
    let node = Node {
        height: percent(100),
        aspect_ratio: Some(SIZE.x as f32 / SIZE.y as f32),
        ..Default::default()
    };
    let image = ImageNode::new(image.clone());
    commands
        .spawn((node, image, Pickable::IGNORE, ChildOf(parent)))
        .id()
}
