use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::{error, fmt};
use std::path::{Path, PathBuf};
#[cfg(feature = "shared")]
use {
    alloc::borrow::ToOwned,
    core::{any::Any, panic::AssertUnwindSafe},
};

use bevy_app::App;
use bevy_ecs::resource::Resource;
use bevy_log::{error, info};

use crate::{metadata::CheckedLibrary, record::BUILD, Build, Difference, ExtensionInfo};

/// Why an extension was not loaded, or could not be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionError {
    /// The editor is built without the `bevy_editor_extensions` feature.
    NoSharedBevy,
    /// The shared Bevy library is not the one the editor was built with.
    OtherSharedBevy(Vec<Difference>),
    /// The metadata cannot be read.
    NoMetadata {
        /// The metadata file.
        file: PathBuf,
        /// What the system says.
        error: String,
    },
    /// The metadata is not what [`ExtensionInfo::write`] writes.
    DamagedMetadata {
        /// The metadata file.
        file: PathBuf,
        /// What is wrong with it.
        error: String,
    },
    /// The metadata is in the format of another editor.
    OtherFormat {
        /// The metadata file.
        file: PathBuf,
        /// The number of its format.
        format: u32,
    },
    /// The extension was built for another editor.
    OtherBuild(Vec<Difference>),
    /// The library cannot be read.
    NoLibrary {
        /// The library.
        library: PathBuf,
        /// What the system says.
        error: String,
    },
    /// The library has another checksum than the one in the metadata.
    OtherLibrary {
        /// The library.
        library: PathBuf,
    },
    /// An extension with the same name is loaded.
    LoadedTwice,
    /// The system cannot open the library.
    Open(String),
    /// The plugin of the extension panicked while it was added.
    Panicked(String),
    /// The library was built without `bevy::editor_extension!`.
    NoExtension {
        /// The library.
        library: PathBuf,
    },
    /// The folder of the extension cannot be written.
    Write {
        /// The folder.
        folder: PathBuf,
        /// What the system says.
        error: String,
    },
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |f: &mut fmt::Formatter<'_>, differences: &[Difference]| {
            differences
                .iter()
                .try_for_each(|difference| write!(f, "\n  {difference}"))
        };
        match self {
            Self::NoSharedBevy => write!(
                f,
                "This editor cannot load extensions. That needs an editor built with the shared Bevy library."
            ),
            Self::OtherSharedBevy(differences) => {
                write!(
                    f,
                    "The shared Bevy library next to the editor belongs to another editor. Install the \
                    editor again. In this list it stands for the extension:"
                )?;
                list(f, differences)
            }
            Self::NoMetadata { file, error } => {
                write!(f, "{} cannot be read: {error}", file.display())
            }
            Self::DamagedMetadata { file, error } => {
                write!(f, "{} is damaged: {error}", file.display())
            }
            Self::OtherFormat { file, format } => write!(
                f,
                "{} has the format {format}, which this editor does not know.",
                file.display()
            ),
            Self::OtherBuild(differences) => {
                write!(f, "It was built for another editor:")?;
                list(f, differences)
            }
            Self::NoLibrary { library, error } => {
                write!(f, "{} cannot be read: {error}", library.display())
            }
            Self::OtherLibrary { library } => write!(
                f,
                "{} is not the library that {} describes. One of the two was changed or damaged.",
                library.display(),
                ExtensionInfo::FILE
            ),
            Self::LoadedTwice => write!(f, "An extension with this name is already loaded."),
            Self::Open(error) => write!(
                f,
                "The library does not fit this editor, although both were built from the same Bevy. This \
                happens when the extension has other Cargo profile settings, when one of its dependencies \
                turns on a feature of a crate that Bevy uses too, or when the two took Bevy from different \
                places. The system says: {error}"
            ),
            Self::Panicked(message) => write!(
                f,
                "Its plugin panicked while it was added: {message}\nWhat it added before that is still there."
            ),
            Self::NoExtension { library } => write!(
                f,
                "{} is not an extension. It has no `bevy::editor_extension!`.",
                library.display()
            ),
            Self::Write { folder, error } => {
                write!(f, "Cannot write to {}: {error}", folder.display())
            }
        }
    }
}

impl error::Error for ExtensionError {}

/// An extension that was not loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedExtension {
    /// The folder it is in.
    pub folder: PathBuf,
    /// Its metadata, when that could be read.
    pub info: Option<ExtensionInfo>,
    /// Why it was not loaded.
    pub error: ExtensionError,
}

impl RefusedExtension {
    /// The name of the extension, or its folder when the name is not known.
    pub fn name(&self) -> String {
        match &self.info {
            Some(info) => info.name.clone(),
            None => self.folder.display().to_string(),
        }
    }
}

/// The extensions the editor was started with.
#[derive(Resource, Default, Clone, Debug)]
pub struct EditorExtensions {
    /// The extensions that run in the editor.
    pub loaded: Vec<ExtensionInfo>,
    /// The extensions that were not loaded.
    pub refused: Vec<RefusedExtension>,
}

/// Loads extensions into an editor.
pub trait EditorExtensionAppExt {
    /// Loads the extensions in `folders` and adds their plugins to the app. `editor` is what
    /// `bevy::editor_build!()` returns in the program of the editor.
    ///
    /// Each folder holds a library and its [`ExtensionInfo`], which are checked before the library is
    /// opened. An extension that does not fit is listed in [`EditorExtensions::refused`]. One that fits
    /// runs with all rights of the program, so only load what the user chose.
    ///
    /// Call it before the app runs, after the plugins that the extensions build on.
    fn load_editor_extensions(
        &mut self,
        folders: impl IntoIterator<Item = PathBuf>,
        editor: Option<Build>,
    ) -> &mut Self;
}

impl EditorExtensionAppExt for App {
    fn load_editor_extensions(
        &mut self,
        folders: impl IntoIterator<Item = PathBuf>,
        editor: Option<Build>,
    ) -> &mut Self {
        self.init_resource::<EditorExtensions>();
        for folder in folders {
            let info = ExtensionInfo::read(&folder);
            let result = editor
                .as_ref()
                .ok_or(ExtensionError::NoSharedBevy)
                .and_then(|editor| {
                    let info = info.clone()?;
                    load(self, &folder, &info, editor)?;
                    Ok(info)
                });
            let mut extensions = self.world_mut().resource_mut::<EditorExtensions>();
            match result {
                Ok(info) => {
                    info!("Loaded the extension {} {}", info.name, info.version);
                    extensions.loaded.push(info);
                }
                Err(error) => {
                    let refused = RefusedExtension {
                        folder,
                        info: info.ok(),
                        error,
                    };
                    error!(
                        "The extension {} was not loaded. {}",
                        refused.name(),
                        refused.error
                    );
                    extensions.refused.push(refused);
                }
            }
        }
        self
    }
}

fn load(
    app: &mut App,
    folder: &Path,
    info: &ExtensionInfo,
    editor: &Build,
) -> Result<(), ExtensionError> {
    let features: Vec<_> = editor.bevy_features.iter().map(String::as_str).collect();
    let shared = Build::new(&BUILD, &features);
    let differences = editor.differences(&shared);
    if !differences.is_empty() {
        return Err(ExtensionError::OtherSharedBevy(differences));
    }
    let library = info.check(folder, editor)?;
    let extensions = app.world().resource::<EditorExtensions>();
    if extensions
        .loaded
        .iter()
        .any(|other| other.name == info.name)
    {
        return Err(ExtensionError::LoadedTwice);
    }
    open(app, &library)
}

#[cfg(not(feature = "shared"))]
fn open(_: &mut App, _: &CheckedLibrary) -> Result<(), ExtensionError> {
    Err(ExtensionError::NoSharedBevy)
}

#[cfg(feature = "shared")]
fn open(app: &mut App, library: &CheckedLibrary) -> Result<(), ExtensionError> {
    let add_plugin = crate::library::open(library)?;
    std::panic::catch_unwind(AssertUnwindSafe(|| add_plugin(app)))
        .map_err(|panic| ExtensionError::Panicked(message(&*panic)))
}

#[cfg(feature = "shared")]
fn message(panic: &(dyn Any + Send)) -> String {
    match (panic.downcast_ref::<&str>(), panic.downcast_ref::<String>()) {
        (Some(text), _) => (*text).to_owned(),
        (_, Some(text)) => text.clone(),
        _ => "no message".to_owned(),
    }
}
