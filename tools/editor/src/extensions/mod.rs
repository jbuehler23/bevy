//! The extensions that are installed, the ones the project uses, and whether the user trusts them.
//!
//! # Where things are
//!
//! - `bevy_editor.toml` in the folder of the project lists the extensions it uses. It is meant to be
//!   shared with the project, and it can neither install nor trust anything.
//! - The data folder of the user has the installed packages and what was starting when an editor ended.
//! - The settings folder of the user has the answers about trust, by the checksum of the package.

mod dialogs;
mod operations;
mod project_file;
#[cfg(test)]
mod tests;

use alloc::collections::VecDeque;
use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use bevy::{
    editor::{
        extension::{
            check_editor, check_editor_extension, Build, EditorExtensions, ExtensionFile,
            ExtensionId, ExtensionInfo, ExtensionObstacle, ExtensionStart, ExtensionStore,
            InstallError, InstalledExtension, ListedExtension,
        },
        is_unattended,
        remote::{EditorProblem, EditorRemoteAppExt},
    },
    operations::remote::read_params,
    platform::dirs::preferences_dir,
    prelude::*,
    remote::BrpResult,
};
use serde_json::{json, Value};

use crate::{arguments::ExtensionArguments, project::Project, SETTINGS};

/// Lists the extensions of the user and the project, and lets the user install, use and trust them.
/// [`ProjectExtensions`] and [`EditorExtensions`] have to be there when the app runs.
pub struct ExtensionsPlugin;

impl Plugin for ExtensionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<EditorExtensions>()
            .add_editor_problems(extension_problems);
        operations::build(app);
        dialogs::build(app);
    }
}

/// What the editor knows about the extensions of the user and the project.
#[derive(Resource)]
pub struct ProjectExtensions {
    /// The extensions that the project uses, in the order of its file, and then the other installed ones.
    pub list: Vec<ListedExtension>,
    /// Why this editor cannot use extensions.
    pub unavailable: Option<String>,
    /// Why the list is not complete.
    pub problem: Option<String>,
    /// Why no extension of the project was loaded at the start.
    start_problem: Option<String>,
    project: Project,
    is_project_trusted: bool,
    store: Option<ExtensionStore>,
    build: Option<Build>,
    arguments: ExtensionArguments,
    /// The names of the extensions in the arguments.
    named: Vec<String>,
    /// The extensions of the project that were loaded at the start.
    started: Vec<ExtensionId>,
    /// What happened last, for the dialog.
    message: Option<String>,
    /// The extensions to tell about, which are off since an editor ended.
    ended: Vec<ExtensionId>,
    /// The names of the extensions to ask about.
    questions: VecDeque<String>,
}

/// What to do with the extensions when the editor starts.
pub struct StartPlan {
    pub extensions: ProjectExtensions,
    pub files: Vec<ExtensionFile>,
    pub start: Option<ExtensionStart>,
}

impl StartPlan {
    /// Chooses the extensions that `project` and the arguments of the program want. Those of the project
    /// are only loaded if the user has installed and trusted them, and trusts the project.
    pub fn new(
        project: &Project,
        is_project_trusted: bool,
        arguments: ExtensionArguments,
        build: Option<Build>,
    ) -> Self {
        Self::with_store(project, is_project_trusted, arguments, build, own_store())
    }

    fn with_store(
        project: &Project,
        is_project_trusted: bool,
        arguments: ExtensionArguments,
        build: Option<Build>,
        store: Result<ExtensionStore, String>,
    ) -> Self {
        let unavailable = check_editor(build.as_ref())
            .map_err(|error| error.to_string())
            .and(store.as_ref().map(|_| ()).map_err(Clone::clone))
            .err();
        let named = arguments.files.iter();
        let named = named.filter_map(|file| ExtensionInfo::read(file).ok());
        let mut extensions = ProjectExtensions {
            list: Vec::new(),
            unavailable,
            problem: None,
            start_problem: None,
            project: project.clone(),
            is_project_trusted,
            store: store.ok(),
            build,
            named: named.map(|info| info.name).collect(),
            arguments,
            started: Vec::new(),
            message: None,
            ended: Vec::new(),
            questions: VecDeque::new(),
        };
        let mut files = Vec::new();
        let start = extensions.start(&mut files);
        files.extend(extensions.arguments.files.iter().cloned().map(Into::into));
        Self {
            extensions,
            files,
            start,
        }
    }
}

impl ProjectExtensions {
    /// Adds the extensions to load to `files`.
    fn start(&mut self, files: &mut Vec<ExtensionFile>) -> Option<ExtensionStart> {
        if self.arguments.none {
            return None;
        }
        let store = self.store.as_ref().filter(|_| self.unavailable.is_none())?;
        let start = store.packages().exists().then(|| store.start());
        let start = start.transpose();
        self.refresh();
        let start = match start {
            Ok(start) => start,
            Err(error) => {
                self.start_problem = Some(format!(
                    "The extensions of the project are off, because the editor cannot note which one it \
                     loads: {error}"
                ));
                return None;
            }
        };
        let wanted = self.wanted();
        self.started = wanted.iter().map(|(id, _)| id.clone()).collect();
        files.extend(wanted.into_iter().map(|(_, file)| file));
        self.find_news();
        start
    }

    /// Finds the extensions of the project to tell or ask about.
    fn find_news(&mut self) {
        self.ended.clear();
        self.questions.clear();
        let Some(store) = self.store.as_ref().filter(|_| self.is_project_trusted) else {
            return;
        };
        let untold = store.untold();
        let is_untold = |listed: &&ListedExtension| {
            let id = listed.installed.as_ref().map(|installed| &installed.id);
            listed.used.is_some() && id.is_some_and(|id| untold.contains(id))
        };
        let ended = self.list.iter().filter(is_untold);
        self.ended = ended
            .filter_map(|listed| Some(listed.installed.as_ref()?.id.clone()))
            .collect();
        let is_unknown = |listed: &&ListedExtension| {
            listed.used.is_some() && listed.obstacle == Some(ExtensionObstacle::NotAsked)
        };
        let unknown = self.list.iter().filter(is_unknown);
        self.questions = unknown.map(|listed| listed.name.clone()).collect();
    }

    /// Lets the extensions of `project` load with the next start and asks about the ones the user does not
    /// know.
    pub fn trust_project(&mut self, project: &Project) {
        self.project = project.clone();
        self.is_project_trusted = true;
        self.refresh();
        if !self.arguments.none {
            self.find_news();
        }
    }

    /// Reads the file of the project and the folder of the user again.
    pub fn refresh(&mut self) {
        self.problem = None;
        self.list.clear();
        let Some(store) = self.store.as_ref().filter(|_| self.unavailable.is_none()) else {
            return;
        };
        let used = project_file::read(&self.project).unwrap_or_else(|problem| {
            self.problem = Some(problem);
            Vec::new()
        });
        match store.list(&used, self.build.as_ref()) {
            Ok(list) => self.list = list,
            Err(error) => {
                let folder = store.packages().display();
                self.problem = Some(format!("{folder} cannot be read: {error}"));
            }
        }
    }

    /// The extension `name`, if it is installed or used.
    pub fn get(&self, name: &str) -> Option<&ListedExtension> {
        self.list.iter().find(|listed| listed.name == name)
    }

    /// The extensions of the project that the next start would load.
    fn wanted(&self) -> Vec<(ExtensionId, ExtensionFile)> {
        let wanted = self.list.iter().filter(|_| self.is_project_trusted);
        let wanted = wanted.filter(|listed| !self.named.contains(&listed.name));
        let wanted = wanted.filter_map(|listed| {
            let id = listed.installed.as_ref()?.id.clone();
            Some((id, listed.to_load()?))
        });
        wanted.collect()
    }

    /// Whether the next start would load other extensions than this one did.
    pub fn needs_restart(&self) -> bool {
        let mut wanted: Vec<_> = self
            .wanted()
            .into_iter()
            .map(|(id, _)| id.checksum)
            .collect();
        let mut started: Vec<_> = self.started.iter().map(|id| id.checksum.clone()).collect();
        wanted.sort();
        started.sort();
        wanted != started
    }

    fn is_started(&self, listed: &ListedExtension) -> bool {
        let installed = listed.installed.as_ref();
        installed.is_some_and(|installed| self.started.contains(&installed.id))
    }

    /// Why an extension that the project uses is off or is another one than it names. An extension that
    /// the user does not trust is off by choice.
    fn trouble(&self, listed: &ListedExtension) -> Option<String> {
        let used = listed.used.as_deref()?;
        if !self.is_project_trusted {
            return None;
        }
        let name = &listed.name;
        let state = match &listed.obstacle {
            Some(ExtensionObstacle::NotInstalled) => {
                return Some(format!(
                    "The project uses {name} {used}, which is not installed."
                ));
            }
            Some(ExtensionObstacle::NotTrusted) => return None,
            Some(ExtensionObstacle::Unfit(error)) => Some(error.to_string()),
            Some(ExtensionObstacle::NotAsked) => {
                Some("It is off until you say that you trust it.".to_owned())
            }
            Some(ExtensionObstacle::EndedEditor) => Some(
                "It is off, because an editor ended while it was starting. \
                The editor may also have ended for another reason."
                    .to_owned(),
            ),
            None => None,
        };
        let version = listed.installed.as_ref().map(|it| &it.id.version);
        let other = version
            .filter(|version| *version != used)
            .map(|version| format!("The project uses {name} {used}, and {version} is installed."));
        let texts: Vec<_> = other.into_iter().chain(state).collect();
        (!texts.is_empty()).then(|| texts.join(" "))
    }

    /// What is wrong with all extensions together.
    fn problems(&self) -> impl Iterator<Item = &str> {
        let start_problem = self.start_problem.iter();
        let start_problem = start_problem.filter(|_| !self.wanted().is_empty());
        start_problem.chain(&self.problem).map(String::as_str)
    }

    /// What is wrong with the extensions of the project, with their names.
    fn troubles(&self) -> Vec<(Option<&str>, String)> {
        let problems = self.problems().map(|problem| (None, problem.to_owned()));
        let troubles = self.list.iter().filter_map(|listed| {
            let trouble = self.trouble(listed)?;
            Some((Some(listed.name.as_str()), trouble))
        });
        problems.chain(troubles).collect()
    }

    /// Says in one or two sentences what state the extension is in.
    fn status(&self, listed: &ListedExtension, loaded: &EditorExtensions) -> String {
        if let Some(trouble) = self.trouble(listed) {
            return trouble;
        }
        let file = listed.installed.as_ref().map(|installed| &installed.file);
        let mut refused = loaded.refused.iter();
        let refused = refused.find(|refused| Some(&refused.file) == file);
        let is_started = self.is_started(listed);
        match &listed.obstacle {
            _ if self.named.contains(&listed.name) => {
                "Another file was named for it when the editor was started.".to_owned()
            }
            Some(ExtensionObstacle::Unfit(error)) => error.to_string(),
            Some(ExtensionObstacle::NotTrusted) => {
                "It is off, because you do not trust it.".to_owned()
            }
            _ if is_started && let Some(refused) = refused => {
                format!("It was not loaded. {}", refused.error)
            }
            _ if listed.used.is_none() && is_started => "It stops with the next start.".to_owned(),
            _ if listed.used.is_none() => "It fits this editor.".to_owned(),
            _ if !self.is_project_trusted => {
                "It is off, because you did not say that you trust the project.".to_owned()
            }
            _ if is_started => "It is loaded.".to_owned(),
            _ if self.start_problem.is_some() => {
                "It is off, because the editor could not note that it starts.".to_owned()
            }
            _ => "It starts with the next start.".to_owned(),
        }
    }
}

/// The folder that the libraries of extensions are unpacked in.
pub fn cache_folder() -> Option<PathBuf> {
    Some(own_folder(Place::Cache, |name| env::var_os(name))?.join("extensions"))
}

/// Opens the extension in `file` without adding its plugin. Returns its name, or why it does not fit.
#[expect(unsafe_code, reason = "The compiler cannot check the library.")]
pub fn check_extension(file: &Path) -> Result<String, String> {
    let cache =
        own_folder(Place::Cache, |name| env::var_os(name)).map(|caches| caches.join("checked"));
    let editor = bevy::editor_build!();
    // SAFETY: The user named the file to open it, so its code is trusted like a program they start.
    let result = unsafe { check_editor_extension(file, cache.as_deref(), editor.as_ref()) };
    result
        .map(|info| format!("{} {}", info.name, info.version))
        .map_err(|error| error.to_string())
}

/// The packages that the user has installed and the answers about them.
fn own_store() -> Result<ExtensionStore, String> {
    let data = own_folder(Place::Data, |name| env::var_os(name));
    let settings = preferences_dir().map(|folder| folder.join(SETTINGS));
    let folders = data.zip(settings).ok_or("No folder of the user is known")?;
    Ok(ExtensionStore::new(
        folders.0.join("extensions"),
        folders.1.join("extensions"),
    ))
}

/// What a folder of the user is for.
#[derive(Clone, Copy)]
enum Place {
    /// Files the editor can make again.
    Cache,
    /// Files it cannot make again.
    Data,
}

/// The folder of the editor for such files. There is none when `variable` names no folder of the user.
fn own_folder(place: Place, variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = |name: &str| {
        let folder = variable(name).map(PathBuf::from);
        folder.filter(|folder| folder.is_absolute())
    };
    let (windows, apple, name, unix) = match place {
        Place::Cache => ("LOCALAPPDATA", "Library/Caches", "XDG_CACHE_HOME", ".cache"),
        Place::Data => (
            "APPDATA",
            "Library/Application Support",
            "XDG_DATA_HOME",
            ".local/share",
        ),
    };
    let parent = if cfg!(windows) {
        folder(windows)
    } else if cfg!(target_vendor = "apple") {
        folder("HOME").map(|home| home.join(apple))
    } else {
        folder(name).or_else(|| Some(folder("HOME")?.join(unix)))
    };
    Some(parent?.join(SETTINGS))
}

/// Copies the package `file` to the folder of the user.
fn install(
    world: &mut World,
    file: &Path,
    replace: bool,
) -> Result<InstalledExtension, InstallError> {
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    let store = extensions.store.as_ref();
    let store = store.ok_or_else(|| InstallError::NotWritten("there is no folder".to_owned()))?;
    let installed = store.install(file, replace)?;
    let ExtensionId { name, version, .. } = &installed.id;
    extensions.message = Some(format!("{name} {version} is installed."));
    extensions.refresh();
    Ok(installed)
}

fn remove(world: &mut World, name: &str) -> Result<(), String> {
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    let store = extensions.store.as_ref().ok_or("There is no folder")?;
    let removed = store.remove(name);
    removed.map_err(|error| format!("{name} cannot be removed: {error}"))?;
    extensions.message = None;
    extensions.refresh();
    Ok(())
}

/// Lets the project use an extension or not. A person is asked first whether they trust it.
fn set_used(world: &mut World, name: &str, is_used: bool) -> Result<(), String> {
    let asks_nobody = is_unattended(world);
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    extensions.refresh();
    let mut version = None;
    if is_used {
        let listed = extensions.get(name);
        let installed = listed.and_then(|listed| Some((listed, listed.installed.as_ref()?)));
        let (listed, installed) = installed.ok_or_else(|| format!("{name} is not installed"))?;
        match &listed.obstacle {
            Some(ExtensionObstacle::Unfit(error)) => {
                return Err(format!("{name} does not fit this editor. {error}"));
            }
            Some(ExtensionObstacle::NotAsked | ExtensionObstacle::NotTrusted) if asks_nobody => {
                return Err(format!(
                    "Nobody said yet that they trust {name}. Only a person can, in the window of the editor"
                ));
            }
            Some(ExtensionObstacle::NotAsked | ExtensionObstacle::NotTrusted) => {
                dialogs::ask_about_trust(world, name, true);
                return Ok(());
            }
            _ => version = Some(installed.id.version.clone()),
        }
    }
    extensions.write_used(name, version.as_deref())
}

impl ProjectExtensions {
    fn write_used(&mut self, name: &str, version: Option<&str>) -> Result<(), String> {
        project_file::write(&self.project, name, version)?;
        self.message = None;
        self.refresh();
        Ok(())
    }

    fn installed(&self, name: &str) -> Result<(&ExtensionStore, &InstalledExtension), String> {
        let listed = self.get(name);
        let installed = listed.and_then(|listed| listed.installed.as_ref());
        let found = self.store.as_ref().zip(installed);
        found.ok_or_else(|| format!("{name} is not installed"))
    }
}

/// Lets an extension start again that was starting when an editor ended.
fn try_again(world: &mut World, name: &str) -> Result<(), String> {
    let mut extensions = world.resource_mut::<ProjectExtensions>();
    let (store, installed) = extensions.installed(name)?;
    let written = store.try_again(&installed.id.checksum);
    written.map_err(|error| format!("{name} stays off: {error}"))?;
    extensions.message = None;
    extensions.refresh();
    Ok(())
}

fn extension_problems(world: &mut World) -> Vec<EditorProblem> {
    let problem = |message: String, details: String, file: Option<String>| EditorProblem {
        kind: "extension".into(),
        message,
        details,
        file,
        line: None,
        column: None,
        entity: None,
    };
    let refused = world.resource::<EditorExtensions>().refused.iter();
    let refused = refused.map(|refused| {
        let message = format!("The extension {} was not loaded", refused.name());
        let file = refused.file.display().to_string();
        problem(message, refused.error.to_string(), Some(file))
    });
    let extensions = world.get_resource::<ProjectExtensions>();
    let troubles = extensions.into_iter().flat_map(ProjectExtensions::troubles);
    let troubles = troubles.map(|(name, details)| match name {
        Some(name) => problem(
            format!("The extension {name} needs attention"),
            details,
            None,
        ),
        None => problem("The extensions cannot all be listed".into(), details, None),
    });
    refused.chain(troubles).collect()
}

/// Answers `editor.extensions`.
pub fn describe_extensions(
    In(params): In<Option<Value>>,
    extensions: Res<ProjectExtensions>,
    loaded: Res<EditorExtensions>,
) -> BrpResult {
    #[derive(serde::Deserialize, Default)]
    #[serde(default, deny_unknown_fields)]
    struct NoParams {}
    let NoParams {} = read_params(params)?;
    let list = extensions.list.iter().map(|listed| {
        let installed = listed.installed.as_ref();
        json!({
            "name": listed.name,
            "installed": installed.map(|installed| &installed.id.version),
            "used": listed.used,
            "authors": installed.map(|installed| &installed.info.authors),
            "description": installed.map(|installed| &installed.info.description),
            "checksum": installed.map(|installed| &installed.id.checksum),
            "ready": listed.obstacle.is_none() && extensions.is_project_trusted,
            "status": extensions.status(listed, &loaded),
        })
    });
    let problems: Vec<_> = extensions.problems().collect();
    let problem = (!problems.is_empty()).then(|| problems.join(" "));
    Ok(json!({
        "extensions": list.collect::<Vec<_>>(),
        "unavailable": extensions.unavailable,
        "problem": problem,
        "off": extensions.arguments.none,
        "needs_restart": extensions.needs_restart(),
    }))
}
