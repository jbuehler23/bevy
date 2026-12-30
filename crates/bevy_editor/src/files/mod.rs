//! The Project Files panel, which shows a folder and places its files in the open scene.
//!
//! See [`ProjectFilesPlugin`].

mod drag;
mod includes;
mod listing;
mod panel;
mod picture;
mod place;
mod thumbnail;
mod types;

#[cfg(test)]
pub(crate) mod tests;

pub use listing::ProjectFile;
pub use picture::{model_picture, FilePicture, PictureProgress, PictureStage};
pub(crate) use place::place_ahead;
pub use place::{PlaceFile, StartScene};
pub use thumbnail::{image_thumbnail, ImageThumbnail};
pub use types::{FileDrop, FileType, FileTypeAppExt, FileTypes};

use alloc::{
    borrow::ToOwned,
    string::{String, ToString},
    sync::Arc,
    vec::Vec,
};
use core::time::Duration;
use std::path::{Path, PathBuf};

use bevy_app::{App, Plugin, PostUpdate, PreUpdate, Update};
use bevy_ecs::prelude::*;
use bevy_inspector::overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement};
use bevy_log::warn;
use bevy_operations::{menu::OperationContextMenuAppExt, prelude::*};
use bevy_picking::PickingSystems;
use bevy_platform::{collections::HashSet, time::Instant};
use bevy_reflect::Reflect;
use bevy_tasks::{futures::check_ready, IoTaskPool, Task};
use bevy_transform::TransformSystems;
use bevy_ui::UiSystems;
use bevy_ui_widgets::{DockEdge, VirtualListSystems};

use crate::{
    cancel_with, pipelines::count_pipelines, EditorMenuAppExt, EditorMenuEntry, EditorSceneAppExt,
    ScenePaneMenus,
};
use listing::{folder_of, Listing};
use picture::{make_pictures, show_pictures, PictureNode, Pictures, Stage};

const NO_FILE: &str = "No file is selected";
/// The time between two looks at the folder.
const PAUSE: Duration = Duration::from_secs(1);

/// Adds a panel with the files of a folder, and places them in the open scene.
///
/// What the panel shows and does for a file comes from its [`FileType`]. A file whose type can be
/// placed is dragged into a viewport, where it is shown under the pointer until it is dropped, or on a
/// row of the entity tree. A drop is one step of the history of the scene, like the operation
/// [`PlaceFile`].
///
/// The folder is read in the background, again and again while the panel is shown. Files are never
/// changed.
///
/// Models show a picture that is drawn while they can be seen. Other types can have one too, see
/// [`FileType::with_picture`].
///
/// The folder has to be the root of the default asset source, so that the paths in it are the paths of
/// the assets. This is for a program that edits scene files with
/// [`EditorScenePlugin`](crate::EditorScenePlugin), so `DefaultPlugins` does not add it.
#[derive(Clone, Debug)]
pub struct ProjectFilesPlugin {
    /// The folder to show.
    pub folder: PathBuf,
    /// The folder where the pictures of files are kept between runs, or `None` to make them again.
    /// Nothing else may be in it.
    pub picture_folder: Option<PathBuf>,
}

impl ProjectFilesPlugin {
    /// The key of the panel.
    pub const PANEL: &'static str = "editor.files";

    /// The context menu of a file. Its operations get the argument `path`.
    pub const CONTEXT_MENU: &'static str = "editor.file";

    /// A plugin for the panel with the files of `folder`.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            picture_folder: None,
        }
    }

    /// Keeps the pictures of files in `folder` between runs.
    pub fn with_picture_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        self.picture_folder = Some(folder.into());
        self
    }
}

impl Plugin for ProjectFilesPlugin {
    fn build(&self, app: &mut App) {
        count_pipelines(app);
        app.register_inspector_panel(
            Self::PANEL,
            InspectorPanel::new(
                "Project Files",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                panel::files_panel,
            ),
        )
        .insert_resource(ProjectFiles::new(self.folder.clone()))
        .init_resource::<FileTypes>()
        .init_resource::<FolderReader>()
        .init_resource::<panel::ShownFiles>()
        .init_resource::<thumbnail::ThumbnailReads>()
        .insert_resource(Pictures::new(self.picture_folder.clone()))
        .register_operation::<OpenFile>()
        .register_operation::<PlaceFile>()
        .add_scene_edit_operation::<PlaceFile>()
        .register_operation::<SetFilesView>()
        .register_operation::<ToggleFileType>()
        .add_context_menu_entry(Self::CONTEXT_MENU, EditorMenuEntry::operation::<OpenFile>())
        .add_context_menu_entry(
            Self::CONTEXT_MENU,
            EditorMenuEntry::operation::<PlaceFile>(),
        )
        .add_scene_pane_menu_entry(
            ScenePaneMenus::ADD,
            EditorMenuEntry::operation::<PlaceFile>().with_label("Selected File"),
        )
        .add_observer(drag::start_drag)
        .add_observer(panel::press_tile)
        .add_observer(panel::click_tile)
        .add_observer(panel::press_folder)
        .add_observer(panel::click_folder_arrow)
        .add_systems(
            PreUpdate,
            drag::follow_drag
                .run_if(resource_exists::<drag::FileDrag>)
                .after(PickingSystems::Last),
        )
        .add_systems(
            Update,
            (
                read_folder.run_if(any_with_component::<panel::FilesPanel>),
                make_pictures
                    .run_if(any_with_component::<PictureNode>.or_else(any_with_component::<Stage>)),
            ),
        )
        .add_systems(
            PostUpdate,
            (
                drag::move_shown
                    .run_if(resource_exists::<drag::FileDrag>)
                    .before(TransformSystems::Propagate),
                (
                    panel::find_shown_files.before(VirtualListSystems),
                    (
                        panel::fill_folder_rows,
                        panel::fill_tiles,
                        panel::color_rows,
                        panel::sync_toolbar,
                        thumbnail::show_badges,
                        thumbnail::read_thumbnails,
                        show_pictures,
                    )
                        .chain()
                        .after(VirtualListSystems)
                        .before(UiSystems::Prepare),
                )
                    .run_if(any_with_component::<panel::FilesPanel>),
            ),
        );
    }
}

/// How the Project Files panel shows the files of a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum FilesView {
    /// Tiles with a preview.
    #[default]
    Grid,
    /// Rows with a name.
    List,
}

/// The files of the Project Files panel, and what it shows of them.
#[derive(Resource, Debug)]
pub struct ProjectFiles {
    folder: PathBuf,
    listing: Arc<Listing>,
    open_folder: String,
    expanded: HashSet<String>,
    selected: Option<String>,
    refusal: Option<String>,
    search: String,
    shown_types: HashSet<String>,
    view: FilesView,
}

impl ProjectFiles {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            listing: Arc::default(),
            open_folder: String::new(),
            expanded: HashSet::from_iter([String::new()]),
            selected: None,
            refusal: None,
            search: String::new(),
            shown_types: HashSet::default(),
            view: FilesView::default(),
        }
    }

    /// The folder with the files.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// All files, as they were found when the folder was read last.
    pub fn files(&self) -> impl Iterator<Item = &ProjectFile> {
        self.listing.files()
    }

    /// Reads the folder now.
    #[cfg(feature = "remote")]
    pub(crate) fn read_files(&self) -> Vec<ProjectFile> {
        Listing::read(&self.folder).files().cloned().collect()
    }

    /// The path of the selected file in the folder.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Selects a file, or nothing.
    pub fn select(&mut self, path: Option<String>) {
        self.selected = path;
        self.refusal = None;
    }

    /// Whether the panel shows tiles or rows.
    pub fn view(&self) -> FilesView {
        self.view
    }

    /// Shows the files of a folder in the panel. The folder that everything is in has an empty path.
    pub fn open_folder(&mut self, path: impl Into<String>) {
        self.open_folder = path.into();
        let mut above = self.open_folder.as_str();
        while !above.is_empty() {
            above = folder_of(above);
            self.expanded.insert(above.to_owned());
        }
    }

    /// Shows why nothing was done with the file at `path`, until something else is done.
    fn refuse(&mut self, path: &str, problem: &str) {
        warn!("Nothing was done with {path}: {problem}");
        let name = listing::name_of(path);
        self.refusal = Some(match problem.starts_with(name) {
            true => problem.to_owned(),
            false => format!("{name}: {problem}"),
        });
    }

    fn update(&mut self, listing: Listing) {
        while listing.folder(&self.open_folder).is_none() && !self.open_folder.is_empty() {
            self.open_folder = folder_of(&self.open_folder).to_owned();
        }
        self.expanded
            .retain(|folder| listing.folder(folder).is_some());
        self.selected.take_if(|path| listing.file(path).is_none());
        self.listing = Arc::new(listing);
    }
}

/// Reads the folder in the background, and again some time after it was read.
#[derive(Resource)]
struct FolderReader {
    task: Option<Task<Option<Listing>>>,
    started: Instant,
    next: Option<Instant>,
    pause: Duration,
}

impl Default for FolderReader {
    fn default() -> Self {
        Self {
            task: None,
            started: Instant::now(),
            next: None,
            pause: PAUSE,
        }
    }
}

fn read_folder(mut reader: ResMut<FolderReader>, mut files: ResMut<ProjectFiles>) {
    let now = Instant::now();
    if let Some(task) = &mut reader.task {
        let Some(listing) = check_ready(task) else {
            return;
        };
        reader.task = None;
        let took = now - reader.started;
        reader.next = Some(now + reader.pause.max(took * 10));
        if let Some(listing) = listing {
            files.update(listing);
        }
    } else if reader.next.is_none_or(|next| now >= next) {
        let folder = files.folder.clone();
        let known = files.listing.clone();
        reader.started = now;
        reader.task = Some(IoTaskPool::get().spawn(async move {
            let listing = Listing::read(&folder);
            (listing != *known).then_some(listing)
        }));
    }
}

const PATH: OperationParam = OperationParam::new::<String>(
    "path",
    "The path of the file in the folder of the project. The selected one if it is left out",
)
.optional();

/// The file in the argument `path`, or else the selected one.
fn target_path(world: &World, args: &OperationArgs) -> Option<String> {
    let path = args.get::<String>("path").cloned();
    path.or_else(|| {
        let files = world.resource::<ProjectFiles>();
        files.selected().map(ToString::to_string)
    })
}

/// Does what [`FileType::on_open`] says for a file, or places it in the scene like [`PlaceFile`].
pub struct OpenFile;

impl OpenFile {
    /// The arguments that open the file at `path` in the folder of the project.
    pub fn args(path: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("path", path.into())
    }
}

impl Operation for OpenFile {
    const ID: &'static str = "files.open";
    const LABEL: &'static str = "Open";
    const DESCRIPTION: &'static str = "Opens the selected file, or places it in the scene";
    const PARAMETERS: &'static [OperationParam] = &[PATH];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let Some(path) = target_path(world, args) else {
                return OperationOutcome::Canceled;
            };
            let ty = world.resource::<FileTypes>().of(&path);
            if let Some(open) = ty.and_then(|(_, ty)| ty.opener()) {
                open(world, &path);
                let reply = world.get_resource_or_init::<OperationReply>();
                return match reply.problem {
                    Some(_) => OperationOutcome::Canceled,
                    None => OperationOutcome::Finished,
                };
            }
            match world.run_operation_for_reply(PlaceFile::ID, PlaceFile::args(path)) {
                Ok((outcome, reply)) => {
                    world.insert_resource(reply);
                    outcome
                }
                Err(error) => cancel_with(world, error.to_string()),
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_open(world, args).is_none(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| cannot_open(world, args),
        ))
    }
}

fn cannot_open(world: &World, args: &OperationArgs) -> Option<String> {
    let Some(path) = target_path(world, args) else {
        return Some(NO_FILE.to_owned());
    };
    let ty = world.resource::<FileTypes>().of(&path);
    match ty {
        Some((_, ty)) if ty.opener().is_some() => None,
        Some((_, ty)) if ty.is_placeable() => {
            place::placing_problem(world, &path, crate::scene::active_scene(world))
        }
        _ => Some("The editor cannot open files of this type".to_owned()),
    }
}

/// Shows the files of the Project Files panel as tiles or as rows.
pub struct SetFilesView;

impl SetFilesView {
    /// The arguments that set `view`.
    pub fn args(view: FilesView) -> OperationArgs {
        OperationArgs::new().with("view", view)
    }
}

impl Operation for SetFilesView {
    const ID: &'static str = "files.view.set";
    const LABEL: &'static str = "Set Files View";
    const DESCRIPTION: &'static str = "Shows the project files as tiles or as rows";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new::<FilesView>("view", "The view")];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut files: ResMut<ProjectFiles>| {
                files.view = *args.required::<FilesView>("view");
                OperationOutcome::Finished
            },
        )
    }
}

/// Shows or hides files of a type in the Project Files panel. While no type is chosen, all files are
/// shown.
pub struct ToggleFileType;

impl ToggleFileType {
    /// The arguments for the type that is registered under `key` in [`FileTypes`].
    pub fn args(key: impl Into<String>) -> OperationArgs {
        OperationArgs::new().with("type", key.into())
    }
}

impl Operation for ToggleFileType {
    const ID: &'static str = "files.type.toggle";
    const LABEL: &'static str = "Toggle File Type";
    const DESCRIPTION: &'static str = "Shows only files of the chosen types";
    const PARAMETERS: &'static [OperationParam] =
        &[OperationParam::new::<String>("type", "The key of the type")];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut files: ResMut<ProjectFiles>| {
                let key = args.required::<String>("type");
                if !files.shown_types.remove(key) {
                    files.shown_types.insert(key.clone());
                }
                OperationOutcome::Finished
            },
        )
    }
}

impl ProjectFiles {
    /// The files to show, in the order they are shown.
    fn shown(&self, types: &FileTypes) -> Vec<ProjectFile> {
        let search = self.search.to_lowercase();
        let is_type_shown = |file: &&ProjectFile| {
            self.shown_types.is_empty()
                || types
                    .of(&file.path)
                    .is_some_and(|(key, _)| self.shown_types.contains(key))
        };
        if search.trim().is_empty() {
            let folder = self.listing.folder(&self.open_folder);
            let files = folder.into_iter().flat_map(|folder| &folder.files);
            return files.filter(is_type_shown).cloned().collect();
        }
        let files = self.listing.files();
        files
            .filter(|file| file.matches(&search))
            .filter(is_type_shown)
            .cloned()
            .collect()
    }
}
