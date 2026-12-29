use alloc::string::String;
use std::{fs, path::Path};

use bevy_asset::{Assets, RenderAssetUsages};
use bevy_ecs::prelude::*;
use bevy_feathers::display::label_dim;
use bevy_image::{CompressedImageFormats, Image, ImageFormat, ImageSampler, ImageType};
use bevy_scene::prelude::*;
use bevy_tasks::{futures::check_ready, AsyncComputeTaskPool, Task};
use bevy_ui::{percent, widget::ImageNode, AlignItems, JustifyContent, Node};

use super::{FileTypes, ProjectFiles};

/// The most pixels a thumbnail has on a side.
const SIZE: u32 = 128;
/// Files with more bytes get no thumbnail.
const LARGEST_FILE: u64 = 64 * 1024 * 1024;
/// How many images are read at the same time.
const MOST_READ: usize = 2;

/// Shows a small copy of an image file in its node, and the badge of the file until it is read. The
/// copy is made when this is spawned and dropped with it.
#[derive(Component, Clone, Debug, Default)]
#[require(ThumbnailState)]
pub struct ImageThumbnail {
    /// The path of the image in the folder of [`ProjectFiles`].
    pub path: String,
}

#[derive(Component, Default)]
pub(super) enum ThumbnailState {
    #[default]
    Waiting,
    Reading(Task<Option<Image>>),
    Done,
}

/// A scene with an [`ImageThumbnail`] that fills the node it is in. It is the preview of the built-in
/// type for images.
pub fn image_thumbnail(path: &str) -> impl Scene + use<> {
    let thumbnail = ImageThumbnail { path: path.into() };
    bsn! {
        thumbnail
        Node {
            width: percent(100),
            height: percent(100),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
        }
    }
}

pub(super) fn show_badges(
    added: Query<(Entity, &ImageThumbnail), Added<ImageThumbnail>>,
    types: Res<FileTypes>,
    mut commands: Commands,
) {
    for (entity, thumbnail) in &added {
        let badge = types.badge(&thumbnail.path);
        commands
            .entity(entity)
            .queue_spawn_related_scenes::<Children>(bsn_list! { @label_dim(badge) });
    }
}

pub(super) fn read_thumbnails(
    mut thumbnails: Query<(Entity, &ImageThumbnail, &mut ThumbnailState)>,
    files: Res<ProjectFiles>,
    mut images: ResMut<Assets<Image>>,
    mut commands: Commands,
) {
    let mut reading = 0;
    for (entity, _, mut state) in &mut thumbnails {
        let ThumbnailState::Reading(task) = state.bypass_change_detection() else {
            continue;
        };
        let Some(image) = check_ready(task) else {
            reading += 1;
            continue;
        };
        *state = ThumbnailState::Done;
        if let Some(image) = image {
            commands
                .entity(entity)
                .despawn_children()
                .insert(ImageNode::new(images.add(image)));
        }
    }
    for (_, thumbnail, mut state) in &mut thumbnails {
        if reading >= MOST_READ {
            break;
        }
        if matches!(*state, ThumbnailState::Waiting) {
            reading += 1;
            let file = files.folder().join(&thumbnail.path);
            let task = AsyncComputeTaskPool::get().spawn(async move { read_small(&file) });
            *state = ThumbnailState::Reading(task);
        }
    }
}

fn read_small(file: &Path) -> Option<Image> {
    let extension = file.extension()?.to_str()?;
    let format = ImageFormat::from_extension(extension)?;
    if fs::metadata(file).ok()?.len() > LARGEST_FILE {
        return None;
    }
    let bytes = fs::read(file).ok()?;
    let image = Image::from_buffer(
        &bytes,
        ImageType::Format(format),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::Default,
        RenderAssetUsages::MAIN_WORLD,
    )
    .ok()?;
    let mut image = image.try_into_dynamic().ok()?;
    if image.width().max(image.height()) > SIZE {
        image = image.thumbnail(SIZE, SIZE);
    }
    let usage = RenderAssetUsages::RENDER_WORLD;
    Some(Image::from_dynamic(image, true, usage))
}
