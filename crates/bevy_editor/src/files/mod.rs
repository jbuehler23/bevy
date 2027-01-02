//! The Project Files panel, which shows a folder and places its files in the open scene.
//!
//! See [`ProjectFilesPlugin`].

mod drag;
mod fields;
mod includes;
mod listing;
mod names;
mod panel;
mod picture;
mod place;
#[cfg(feature = "bevy_settings")]
mod settings;
mod thumbnail;
mod types;

#[cfg(test)]
pub(crate) mod tests;

pub(crate) use drag::FileDrag;
pub use fields::SetAsset;
pub(crate) use fields::{fill_field, fill_symbol, texture_button, FieldOf, FileDropArea};
pub use listing::ProjectFile;
pub(crate) use listing::{folder_of, name_of};
pub(crate) use panel::{FileTile, FilesTools};
pub(crate) use picture::{corners, preview_sphere};
pub use picture::{material_picture, model_picture, FilePicture, PictureProgress, PictureStage};
pub(crate) use place::{entity_name, place_ahead};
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
use bevy_inspector::{
    icons,
    overlay::{InspectorPanel, InspectorPanelAppExt, InspectorPanelPlacement},
};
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
    cancel_with, embed_logo_document, pipelines::count_pipelines, EditorMenuAppExt,
    EditorMenuEntry, EditorSceneAppExt, ScenePaneMenus,
};
use listing::{is_asset, Listing, ProjectFolder, PROJECT};
use picture::{make_pictures, show_pictures, PictureNode, Pictures, StageLight};

const NO_FILE: &str = "No file is selected";
const OUTSIDE: &str = "Only files in the asset folder can be used in a scene";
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
/// The fields of the details panel that point to an asset show its file, and a click opens a list of the
/// files that fit, see [`SetAsset`]. A file of the panel can be dropped on them.
///
/// Whether the panel shows tiles or rows and how much of the project it shows is saved between runs
/// with the `bevy_settings` feature and `SettingsPlugin`.
///
/// Models show a picture that is drawn while they can be seen. Other types can have one too, see
/// [`FileType::with_picture`].
///
/// The folder has to be the root of the default asset source, so that the paths in it are the paths of
/// the assets. This is for a program that edits scene files with
/// [`EditorScenePlugin`](crate::EditorScenePlugin), so `DefaultPlugins` does not add it.
#[derive(Clone, Debug)]
pub struct ProjectFilesPlugin {
    /// The folder with the assets.
    pub folder: PathBuf,
    /// The folder of the whole project. With it the panel can show all files, see [`SetFilesScope`].
    pub project_folder: Option<PathBuf>,
    /// Folders that are not read, such as the one the project is built into.
    pub skipped_folders: Vec<PathBuf>,
    /// The folder where the pictures of files are kept between runs, or `None` to make them again.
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
            project_folder: None,
            skipped_folders: Vec::new(),
            picture_folder: None,
        }
    }

    /// Lets the panel show all files in `folder`, without those in the folders `skipped`.
    pub fn with_project_folder(
        mut self,
        folder: impl Into<PathBuf>,
        skipped: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        self.project_folder = Some(folder.into());
        self.skipped_folders = skipped.into_iter().collect();
        self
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
        embed_logo_document(app);
        app.register_inspector_panel(
            Self::PANEL,
            InspectorPanel::new(
                "Project Files",
                InspectorPanelPlacement::edge(DockEdge::Bottom),
                panel::files_panel,
            )
            .with_icon(icons::ASSETS_PANEL),
        )
        .insert_resource(ProjectFiles::new(self))
        .init_resource::<FileTypes>()
        .init_resource::<FolderReader>()
        .init_resource::<panel::ShownFiles>()
        .init_resource::<thumbnail::ThumbnailReads>()
        .insert_resource(Pictures::new(self.picture_folder.clone()))
        .register_operation::<OpenFile>()
        .register_operation::<PlaceFile>()
        .add_scene_edit_operation::<PlaceFile>()
        .insert_resource(fields::widget())
        .register_operation::<SetAsset>()
        .add_scene_edit_operation::<SetAsset>()
        .register_operation::<SetFilesView>()
        .register_operation::<SetFilesScope>()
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
                .run_if(resource_exists::<FileDrag>)
                .after(PickingSystems::Last),
        )
        .add_systems(
            Update,
            (
                read_folder.run_if(any_with_component::<panel::FilesPanel>),
                make_pictures.run_if(
                    any_with_component::<PictureNode>.or_else(any_with_component::<StageLight>),
                ),
            ),
        )
        .add_systems(
            PostUpdate,
            (
                drag::move_shown
                    .run_if(resource_exists::<FileDrag>)
                    .before(TransformSystems::Propagate),
                panel::find_shown_files
                    .run_if(any_with_component::<panel::FilesPanel>)
                    .before(VirtualListSystems),
                (
                    (
                        panel::fill_folder_rows,
                        panel::fill_tiles,
                        panel::color_rows,
                        panel::sync_toolbar,
                    )
                        .chain()
                        .run_if(any_with_component::<panel::FilesPanel>),
                    (
                        thumbnail::show_badges,
                        thumbnail::read_thumbnails,
                        show_pictures,
                    )
                        .chain()
                        .run_if(
                            any_with_component::<panel::FilesPanel>
                                .or_else(any_with_component::<fields::FileSymbol>),
                        ),
                )
                    .chain()
                    .after(VirtualListSystems)
                    .before(UiSystems::Prepare),
            ),
        );
        #[cfg(feature = "bevy_settings")]
        settings::add_settings(app);
    }

    #[cfg(feature = "bevy_settings")]
    fn finish(&self, app: &mut App) {
        settings::restore_settings(app.world_mut());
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

/// Which files the Project Files panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum FilesScope {
    /// Those in the asset folder.
    #[default]
    Assets,
    /// All files of the project.
    Project,
}

/// The files of the Project Files panel, and what it shows of them.
///
/// Files are known by their [`ProjectFile::path`], and folders by a path of the same kind.
#[derive(Resource, Debug)]
pub struct ProjectFiles {
    folder: PathBuf,
    project: Option<ProjectFolder>,
    skipped: Vec<PathBuf>,
    scope: FilesScope,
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
    fn new(plugin: &ProjectFilesPlugin) -> Self {
        let project = plugin.project_folder.as_ref();
        Self {
            folder: plugin.folder.clone(),
            project: project.and_then(|project| ProjectFolder::new(project, &plugin.folder)),
            skipped: plugin.skipped_folders.clone(),
            scope: FilesScope::default(),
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

    /// The folder with the assets.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Where the file at `path` is on the disk.
    pub fn place(&self, path: &str) -> PathBuf {
        match (path.strip_prefix(PROJECT), &self.project) {
            (Some(path), Some(project)) => project.folder.join(path),
            _ => self.folder.join(path),
        }
    }

    /// The files in the asset folder, as they were found when it was read last.
    pub fn files(&self) -> impl Iterator<Item = &ProjectFile> {
        self.listing.files("")
    }

    /// Whether the panel shows the asset folder or the whole project.
    pub fn scope(&self) -> FilesScope {
        self.scope
    }

    /// The folder that everything shown is in.
    fn root(&self) -> &'static str {
        match self.scope {
            FilesScope::Assets => "",
            FilesScope::Project => PROJECT,
        }
    }

    /// The path of the folder that holds the folder at `path`, if that is shown too.
    fn above<'a>(&'a self, path: &'a str) -> Option<&'a str> {
        match (path, &self.project) {
            _ if path == self.root() => None,
            ("", Some(project)) => Some(&project.above_assets),
            _ => Some(folder_of(path)),
        }
    }

    /// Does nothing without a project folder.
    fn set_scope(&mut self, scope: FilesScope) {
        if self.scope == scope || self.project.is_none() {
            return;
        }
        self.scope = scope;
        if scope == FilesScope::Assets {
            self.selected.take_if(|path| !is_asset(path));
            if !is_asset(&self.open_folder) {
                self.open_folder.clear();
            }
        }
        self.refusal = None;
        self.expand_above_open();
    }

    fn expand_above_open(&mut self) {
        let mut folder = self.open_folder.clone();
        while let Some(above) = self.above(&folder).map(ToOwned::to_owned) {
            self.expanded.insert(above.clone());
            folder = above;
        }
    }

    /// How the path of a file or a folder is written in the panel.
    fn shown_path(&self, path: &str) -> String {
        if let Some(path) = path.strip_prefix(PROJECT) {
            return path.to_owned();
        }
        let project = self.project.as_ref();
        let Some(project) = project.filter(|_| self.scope == FilesScope::Project) else {
            return path.to_owned();
        };
        let above = project.above_assets.trim_start_matches(PROJECT);
        let assets = self.folder.to_string_lossy();
        let parts = [above, name_of(&assets), path].into_iter();
        parts
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Reads the folder now.
    pub(crate) fn read_files(&self) -> Vec<ProjectFile> {
        let listing = Listing::read(&self.folder, None, &self.skipped);
        listing.files("").cloned().collect()
    }

    /// The [path](ProjectFile::path) of the selected file.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// The [path](ProjectFile::path) of the folder whose files the panel shows.
    pub(crate) fn shown_folder(&self) -> &str {
        &self.open_folder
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

    /// Shows the files of a folder in the panel. The asset folder has an empty path. For a folder outside
    /// of it, whose path starts with a `/`, the panel shows the whole project.
    pub fn open_folder(&mut self, path: impl Into<String>) {
        let path = path.into();
        if !is_asset(&path) {
            if self.project.is_none() {
                return;
            }
            self.set_scope(FilesScope::Project);
        }
        self.open_folder = path;
        self.expand_above_open();
    }

    /// Shows why nothing was done with the file at `path`, until something else is done.
    fn refuse(&mut self, path: &str, problem: &str) {
        warn!("Nothing was done with {path}: {problem}");
        let name = name_of(path);
        self.refusal = Some(match problem.starts_with(name) {
            true => problem.to_owned(),
            false => format!("{name}: {problem}"),
        });
    }

    fn update(&mut self, listing: Listing) {
        while listing.folder(&self.open_folder).is_none()
            && let Some(above) = self.above(&self.open_folder).map(ToOwned::to_owned)
        {
            self.open_folder = above;
        }
        let has_project = listing.has_project();
        self.expanded
            .retain(|folder| listing.folder(folder).is_some() || !has_project && !is_asset(folder));
        self.selected.take_if(|path| listing.file(path).is_none());
        self.listing = Arc::new(listing);
    }
}

/// Reads the folder in the background, and again some time after it was read.
#[derive(Resource)]
struct FolderReader {
    task: Option<Task<Option<Listing>>>,
    /// What the task reads, or what was read last.
    scope: FilesScope,
    started: Instant,
    next: Option<Instant>,
    pause: Duration,
}

impl Default for FolderReader {
    fn default() -> Self {
        Self {
            task: None,
            scope: FilesScope::default(),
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
        if reader.scope != files.scope {
            reader.next = None;
            return;
        }
        let took = now - reader.started;
        reader.next = Some(now + reader.pause.max(took * 10));
        if let Some(listing) = listing {
            files.update(listing);
        }
    } else if reader.scope != files.scope || reader.next.is_none_or(|next| now >= next) {
        let folder = files.folder.clone();
        let project = files.project.clone();
        let project = project.filter(|_| files.scope == FilesScope::Project);
        let skipped = files.skipped.clone();
        let known = files.listing.clone();
        reader.started = now;
        reader.scope = files.scope;
        reader.task = Some(IoTaskPool::get().spawn(async move {
            let listing = Listing::read(&folder, project.as_ref(), &skipped);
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
        Some((_, ty)) if ty.opens_outside_assets() => None,
        Some((_, ty)) if !is_asset(&path) && (ty.opener().is_some() || ty.is_placeable()) => {
            Some(OUTSIDE.to_owned())
        }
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

/// Shows the asset folder or the whole project in the Project Files panel.
pub struct SetFilesScope;

impl SetFilesScope {
    /// The arguments that set `scope`.
    pub fn args(scope: FilesScope) -> OperationArgs {
        OperationArgs::new().with("scope", scope)
    }
}

impl Operation for SetFilesScope {
    const ID: &'static str = "files.scope.set";
    const LABEL: &'static str = "Set Files Scope";
    const DESCRIPTION: &'static str = "Shows the asset folder or all files of the project";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<FilesScope>(
        "scope",
        "What the panel shows",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(
            |InRef(args): InRef<OperationArgs>, mut files: ResMut<ProjectFiles>| {
                files.set_scope(*args.required::<FilesScope>("scope"));
                OperationOutcome::Finished
            },
        )
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |_: InRef<OperationArgs>, files: Res<ProjectFiles>| files.project.is_some(),
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(
            |_: InRef<OperationArgs>, files: Res<ProjectFiles>| {
                let problem = "The panel knows only the asset folder";
                files.project.is_none().then(|| problem.to_owned())
            },
        ))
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
        let files = self.listing.files(self.root());
        files
            .filter(|file| file.matches(&search))
            .filter(is_type_shown)
            .cloned()
            .collect()
    }
}
