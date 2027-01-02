use alloc::{
    boxed::Box,
    format,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::fmt;

use bevy_app::App;
use bevy_ecs::{entity::Entity, resource::Resource, world::World};
use bevy_image::Image;
use bevy_inspector::icons;
use bevy_mesh::Mesh;
use bevy_pbr::{ShaderMaterial, StandardMaterial};
use bevy_scene::Scene;
use bevy_scene_document::{value_text, BsnValue};
use bevy_text::Font;
use bevy_transform::components::Transform;
use bevy_world_serialization::WorldAsset;

use super::{
    listing::name_of,
    picture::{material_picture, model_picture},
    thumbnail::image_thumbnail,
    FilePicture, ProjectFile,
};
use crate::{materials::show_material_file, LOGO_DOCUMENT};

type Preview = Arc<dyn Fn(&ProjectFile) -> Box<dyn Scene> + Send + Sync>;
type Open = Arc<dyn Fn(&mut World, &str) + Send + Sync>;
type EntityText = Arc<dyn Fn(&str) -> String + Send + Sync>;
type Drop = Arc<dyn Fn(&mut World, &FileDrop) -> Result<Option<Entity>, String> + Send + Sync>;

/// What the Project Files panel shows and does for the files with some extensions.
///
/// A file can be placed in a scene if the type says what entity it becomes with
/// [`placed_as`](Self::placed_as), or what a drop does with [`on_drop`](Self::on_drop). A double click
/// does what [`on_open`](Self::on_open) says, or else places the file in front of the camera.
#[derive(Clone)]
pub struct FileType {
    label: String,
    extensions: Vec<String>,
    badge: Option<String>,
    icon: Option<String>,
    image: Option<String>,
    preview: Option<Preview>,
    picture: Option<FilePicture>,
    /// The type paths of the assets in a file, with their labels.
    pub(super) assets: Vec<(String, String)>,
    open: Option<Open>,
    opens_outside: bool,
    entity: Option<EntityText>,
    drop: Option<Drop>,
}

/// A file that is dropped into a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct FileDrop {
    /// The path of the file in the folder of the project.
    pub path: String,
    /// The entity of the open scene it is dropped on. That is the root for a drop in the viewport.
    pub parent: Entity,
    /// Where it is dropped, relative to `parent`. A drop on a row of the entity tree has no place.
    pub transform: Option<Transform>,
}

impl fmt::Debug for FileType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileType")
            .field("label", &self.label)
            .field("extensions", &self.extensions)
            .finish_non_exhaustive()
    }
}

impl FileType {
    /// A type for files that end with one of `extensions`, which are written without the first dot.
    /// An extension can have a dot in it, such as `layout.toml`.
    pub fn new<E: Into<String>>(
        label: impl Into<String>,
        extensions: impl IntoIterator<Item = E>,
    ) -> Self {
        let extensions = extensions.into_iter().map(|extension| {
            let extension: String = extension.into();
            extension.to_lowercase()
        });
        Self {
            label: label.into(),
            extensions: extensions.collect(),
            badge: None,
            icon: None,
            image: None,
            preview: None,
            picture: None,
            assets: Vec::new(),
            open: None,
            opens_outside: false,
            entity: None,
            drop: None,
        }
    }

    /// Sets the short text that stands for the type. It is the extension of the file otherwise.
    pub fn with_badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    /// Sets the asset path of an icon to show in place of the badge.
    pub fn with_icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Sets the asset path of an image to show in place of the icon and the badge. It keeps its colors and
    /// fills the height of a tile. An SVG file or an image with mipmaps is sharp at every size.
    pub fn with_image(mut self, image: impl Into<String>) -> Self {
        self.image = Some(image.into());
        self
    }

    /// Shows the scene `preview` returns in place of the icon and the badge in the grid. It is only
    /// spawned while the file can be seen. The file can be outside the asset folder, see
    /// [`ProjectFile::asset_path`].
    pub fn with_preview<S: Scene>(
        mut self,
        preview: impl Fn(&ProjectFile) -> S + Send + Sync + 'static,
    ) -> Self {
        self.preview = Some(Arc::new(move |file| -> Box<dyn Scene> {
            Box::new(preview(file))
        }));
        self
    }

    /// Shows a picture of the file in place of the icon and the badge in the grid, if there is no
    /// [`with_preview`](Self::with_preview) and the file is an asset. It is made while the file can be
    /// seen, and kept.
    pub fn with_picture(mut self, picture: FilePicture) -> Self {
        self.picture = Some(picture);
        self
    }

    /// Sets what a double click on a file does. `open` gets the path of the file, and sets the problem of
    /// the [`OperationReply`](bevy_operations::prelude::OperationReply) if it cannot be opened.
    pub fn on_open(mut self, open: impl Fn(&mut World, &str) + Send + Sync + 'static) -> Self {
        self.open = Some(Arc::new(open));
        self
    }

    /// Lets [`on_open`](Self::on_open) open files outside of the asset folder too. Their paths start with a
    /// `/`, see [`ProjectFiles::place`](super::ProjectFiles::place).
    pub fn with_files_outside_assets(mut self) -> Self {
        self.opens_outside = true;
        self
    }

    /// Sets the entity a file becomes in a scene, as scene text for the path of the file. The entity
    /// is shown under the pointer while the file is dragged over the viewport. When it is added, it
    /// gets a [`Transform`], and a name made from that of the file if the text has none.
    pub fn placed_as(mut self, entity: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.entity = Some(Arc::new(entity));
        self
    }

    /// Sets what a drop into a scene does, in place of adding the entity of
    /// [`placed_as`](Self::placed_as). All that `drop` changes in the scene is one step of its history.
    /// If it fails, the scene stays as it was. The entity it returns is selected.
    pub fn on_drop(
        mut self,
        drop: impl Fn(&mut World, &FileDrop) -> Result<Option<Entity>, String> + Send + Sync + 'static,
    ) -> Self {
        self.drop = Some(Arc::new(drop));
        self
    }

    /// The name of the type.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The extensions of the type, in lowercase.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// Whether files of this type can be placed in a scene.
    pub fn is_placeable(&self) -> bool {
        self.entity.is_some() || self.drop.is_some()
    }

    pub(super) fn icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    pub(super) fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    pub(super) fn preview(&self, file: &ProjectFile) -> Option<Box<dyn Scene>> {
        self.preview.as_ref().map(|preview| preview(file))
    }

    pub(super) fn picture(&self) -> Option<&FilePicture> {
        self.picture.as_ref()
    }

    pub(super) fn opener(&self) -> Option<Open> {
        self.open.clone()
    }

    pub(super) fn opens_outside_assets(&self) -> bool {
        self.opens_outside && self.open.is_some()
    }

    pub(super) fn entity_text(&self, path: &str) -> Option<String> {
        self.entity.as_ref().map(|entity| entity(path))
    }

    pub(super) fn drop_handler(&self) -> Option<Drop> {
        self.drop.clone()
    }

    /// How much of the name of a file is an extension of this type.
    fn matched(&self, name: &str) -> Option<usize> {
        let matches = self.extensions.iter().filter(|extension| {
            let start = name.len().checked_sub(extension.len());
            start.is_some_and(|start| {
                name.ends_with(extension.as_str()) && start > 0 && name[..start].ends_with('.')
            })
        });
        matches.map(String::len).max()
    }
}

/// The [`FileType`]s by key, in the order they were registered.
///
/// If a file fits several types, it has the one with the longest extension, and of those the one that
/// was registered last.
#[derive(Resource, Clone, Debug)]
pub struct FileTypes {
    types: Vec<(String, FileType)>,
}

impl FileTypes {
    /// The key of the built-in type for models.
    pub const MODEL: &'static str = "model";
    /// The key of the built-in type for scenes.
    pub const SCENE: &'static str = "scene";
    /// The key of the built-in type for images.
    pub const IMAGE: &'static str = "image";
    /// The key of the built-in type for materials.
    pub const MATERIAL: &'static str = "material";
    /// The key of the built-in type for sounds.
    pub const AUDIO: &'static str = "audio";
    /// The key of the built-in type for fonts.
    pub const FONT: &'static str = "font";
    /// The key of the built-in type for shaders.
    pub const SHADER: &'static str = "shader";
    /// The key of the built-in type for text and data.
    pub const TEXT: &'static str = "text";

    /// Registers a type. One that was registered under the same key is replaced and keeps its place.
    pub fn register(&mut self, key: impl Into<String>, file_type: FileType) -> &mut Self {
        let key = key.into();
        match self.types.iter_mut().find(|(known, _)| *known == key) {
            Some((_, known)) => *known = file_type,
            None => self.types.push((key, file_type)),
        }
        self
    }

    /// Changes the type registered under `key`. Returns whether there is one.
    pub fn update(&mut self, key: &str, change: impl FnOnce(FileType) -> FileType) -> bool {
        let known = self.types.iter_mut().find(|(known, _)| known == key);
        known.is_some_and(|(_, file_type)| {
            *file_type = change(file_type.clone());
            true
        })
    }

    /// Removes the type registered under `key`. Returns whether there was one.
    pub fn remove(&mut self, key: &str) -> bool {
        let count = self.types.len();
        self.types.retain(|(known, _)| known != key);
        self.types.len() != count
    }

    /// The type registered under `key`.
    pub fn get(&self, key: &str) -> Option<&FileType> {
        let mut types = self.iter();
        types.find(|(known, _)| *known == key).map(|(_, ty)| ty)
    }

    /// The types with their keys.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &FileType)> {
        self.types.iter().map(|(key, ty)| (key.as_str(), ty))
    }

    /// The key and the type of the file at `path`.
    pub fn of(&self, path: &str) -> Option<(&str, &FileType)> {
        let name = name_of(path).to_lowercase();
        let fitting = self
            .iter()
            .filter_map(|(key, ty)| Some((ty.matched(&name)?, (key, ty))));
        fitting
            .max_by_key(|(length, _)| *length)
            .map(|(_, found)| found)
    }

    /// The short text for the file at `path`: that of its type, or its extension.
    pub(super) fn badge(&self, path: &str) -> String {
        if let Some((
            _,
            FileType {
                badge: Some(badge), ..
            },
        )) = self.of(path)
        {
            return badge.clone();
        }
        let extension = name_of(path).rsplit_once('.');
        let extension = extension.map(|(_, extension)| extension.to_uppercase());
        extension.unwrap_or_default().chars().take(5).collect()
    }
}

impl Default for FileTypes {
    fn default() -> Self {
        let mut types = Self { types: Vec::new() };
        types
            .register(
                Self::MODEL,
                FileType::new("Model", ["glb", "gltf"])
                    .with_icon(icons::MESH)
                    .with_picture(model_picture())
                    .gives_asset::<WorldAsset>("Scene0")
                    .gives_asset::<Mesh>("Mesh0/Primitive0")
                    .placed_as(|path| {
                        let scene = value_text(&BsnValue::String(format!("{path}#Scene0")));
                        format!("WorldAssetRoot({scene})")
                    }),
            )
            .register(
                Self::SCENE,
                FileType::new("Scene", ["bsn"])
                    .with_image(LOGO_DOCUMENT)
                    .placed_as(|path| {
                        format!(":{}", value_text(&BsnValue::String(path.to_string())))
                    }),
            )
            .register(
                Self::IMAGE,
                FileType::new(
                    "Image",
                    [
                        "png", "jpg", "jpeg", "webp", "bmp", "tga", "gif", "tif", "tiff", "qoi",
                        "exr", "hdr", "ktx2", "dds", "basis", "svg",
                    ],
                )
                .with_preview(|file| image_thumbnail(&file.path))
                .gives_asset::<Image>(""),
            )
            .register(
                Self::MATERIAL,
                FileType::new("Material", ["bmat"])
                    .with_picture(material_picture())
                    .gives_asset::<StandardMaterial>("")
                    .gives_asset::<ShaderMaterial>("")
                    .on_open(show_material_file),
            )
            .register(
                Self::AUDIO,
                FileType::new("Audio", ["ogg", "oga", "wav", "mp3", "flac"])
                    .with_icon(icons::AUDIO_SOURCE)
                    .gives("bevy_audio::audio_source::AudioSource", ""),
            )
            .register(
                Self::FONT,
                FileType::new("Font", ["ttf", "otf", "ttc"]).gives_asset::<Font>(""),
            )
            .register(
                Self::SHADER,
                FileType::new("Shader", ["wgsl", "wesl", "glsl", "vert", "frag", "spv"])
                    .gives("bevy_shader::shader::Shader", ""),
            )
            .register(
                Self::TEXT,
                FileType::new(
                    "Text",
                    ["txt", "md", "json", "toml", "ron", "yaml", "yml", "csv"],
                ),
            );
        types
    }
}

/// Registers [`FileType`]s on an [`App`].
pub trait FileTypeAppExt {
    /// Registers a type in [`FileTypes`], see [`FileTypes::register`].
    fn register_file_type(&mut self, key: impl Into<String>, file_type: FileType) -> &mut Self;
}

impl FileTypeAppExt for App {
    fn register_file_type(&mut self, key: impl Into<String>, file_type: FileType) -> &mut Self {
        self.world_mut()
            .get_resource_or_init::<FileTypes>()
            .register(key, file_type);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_extension_and_the_last_type_win() {
        let mut types = FileTypes::default();
        types.register("layout", FileType::new("Layout", ["layout.toml"]));
        types.register("notes", FileType::new("Notes", ["MD"]));
        let label = |path| types.of(path).map(|(_, ty)| ty.label().to_string());
        assert_eq!(label("a/ROCK.GLB").as_deref(), Some("Model"));
        assert_eq!(label("room.layout.toml").as_deref(), Some("Layout"));
        assert_eq!(label("room.toml").as_deref(), Some("Text"));
        assert_eq!(label("readme.md").as_deref(), Some("Notes"));
        assert_eq!(label("a.png/file"), None);
        assert_eq!(label("glb"), None);
        assert_eq!(types.badge("a/rock.glb"), "GLB");
        assert_eq!(types.badge("a/file"), "");
    }
}
