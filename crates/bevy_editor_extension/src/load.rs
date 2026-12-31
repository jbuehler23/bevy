use alloc::{
    string::{String, ToString},
    vec::Vec,
};
use core::{error, fmt, time::Duration};
use std::path::{Path, PathBuf};
#[cfg(feature = "shared")]
use {
    alloc::borrow::ToOwned,
    core::{any::Any, panic::AssertUnwindSafe},
};

use bevy_app::App;
use bevy_ecs::resource::Resource;
use bevy_log::{error, info};

use crate::{
    cache,
    package::{CheckedEditor, Package},
    start::{self, Suspects},
    Build, Difference, ExtensionId, ExtensionInfo, ExtensionStart,
};

/// How long an unpacked library is kept without being used.
const UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Why an extension was not loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionError {
    /// The editor is built without the `bevy_editor_extensions` feature.
    NoSharedBevy,
    /// The shared Bevy library is not the one the editor was built with.
    OtherSharedBevy(Vec<Difference>),
    /// Nothing tells which source the Bevy of the editor is from.
    UnknownBevy,
    /// The package cannot be read.
    NoPackage {
        /// The package.
        file: PathBuf,
        /// What the system says.
        error: String,
    },
    /// The package is not what `bevy extension pack` writes.
    Damaged {
        /// The package.
        file: PathBuf,
        /// What is wrong with it.
        error: String,
    },
    /// The package is in the format of another editor.
    OtherFormat {
        /// The package.
        file: PathBuf,
        /// The number of its format.
        format: u32,
    },
    /// The package has no library for the platform of the editor.
    OtherPlatform {
        /// The platform of the editor.
        editor: String,
        /// The platforms the package has libraries for.
        extension: Vec<String>,
    },
    /// The extension was built for another editor.
    OtherBuild(Vec<Difference>),
    /// The package has other content than the one that is trusted.
    Changed {
        /// The package.
        file: PathBuf,
    },
    /// The library has another checksum than the one in the metadata.
    OtherLibrary {
        /// The package.
        file: PathBuf,
    },
    /// There is no folder for unpacked libraries that belongs to this user alone.
    NoCacheFolder,
    /// The library cannot be written to the cache folder.
    Unpack {
        /// The folder.
        folder: PathBuf,
        /// What the system says.
        error: String,
    },
    /// The editor cannot note that it loads the extension, so it could not leave one out that ends it.
    NoNote(String),
    /// An extension with the same name is loaded.
    LoadedTwice,
    /// A loaded extension was built from other files of the same crate.
    OtherCrate {
        /// The name of the crate.
        name: String,
        /// The version of the crate.
        version: String,
        /// The name of the loaded extension.
        extension: String,
    },
    /// It has a crate in another state than the editor.
    OtherCrateInEditor {
        /// The name of the crate.
        name: String,
        /// The version of the crate.
        version: String,
    },
    /// The system cannot open the library.
    Open(String),
    /// The plugin of the extension panicked while it was added.
    Panicked(String),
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
            Self::UnknownBevy => write!(
                f,
                "This editor cannot load extensions, because nothing tells which source its Bevy is from. \
                Build it with Bevy from its repository, from a folder with all of its source or from \
                crates.io."
            ),
            Self::NoPackage { file, error } => {
                write!(f, "{} cannot be read: {error}", file.display())
            }
            Self::Damaged { file, error } => {
                write!(f, "{} is damaged: {error}", file.display())
            }
            Self::OtherFormat { file, format } => write!(
                f,
                "{} has the format {format}, which this editor does not know.",
                file.display()
            ),
            Self::OtherPlatform { editor, extension } => write!(
                f,
                "It has no library for {editor}, the platform of this editor. It is for: {}",
                extension.join(", ")
            ),
            Self::OtherBuild(differences) => {
                write!(f, "It was built for another editor:")?;
                list(f, differences)
            }
            Self::Changed { file } => write!(
                f,
                "{} was changed after the editor looked at it.",
                file.display()
            ),
            Self::OtherLibrary { file } => write!(
                f,
                "The library in {} is not the one its metadata describes. One of the two was changed or \
                damaged.",
                file.display()
            ),
            Self::NoCacheFolder => write!(
                f,
                "There is no folder of this user to unpack its library in. Set the variable for the folder \
                of your user or the one for its caches."
            ),
            Self::Unpack { folder, error } => write!(
                f,
                "Its library cannot be unpacked to {}: {error}",
                folder.display()
            ),
            Self::NoNote(error) => {
                write!(f, "The editor cannot note which extension it loads: {error}")
            }
            Self::LoadedTwice => write!(f, "An extension with this name is already loaded."),
            Self::OtherCrate {
                name,
                version,
                extension,
            } => write!(
                f,
                "It has the crate `{name} {version}` in another state than the extension {extension}, which \
                is loaded. Pack both again with the same files of `{name}`."
            ),
            Self::OtherCrateInEditor { name, version } => write!(
                f,
                "It has the crate `{name} {version}` in another state than this editor. Build the editor and \
                pack the extension again with the same files of `{name}`."
            ),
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
        }
    }
}

impl error::Error for ExtensionError {}

/// An extension that was not loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedExtension {
    /// The package.
    pub file: PathBuf,
    /// Its metadata, when that could be read.
    pub info: Option<ExtensionInfo>,
    /// Why it was not loaded.
    pub error: ExtensionError,
}

impl RefusedExtension {
    /// The name of the extension, or its package when the name is not known.
    pub fn name(&self) -> String {
        match &self.info {
            Some(info) => info.name.clone(),
            None => self.file.display().to_string(),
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

impl EditorExtensions {
    /// The extensions whose code can have left something in the world.
    pub(crate) fn opened(&self) -> impl Iterator<Item = &ExtensionInfo> {
        let is_open =
            |refused: &&RefusedExtension| matches!(refused.error, ExtensionError::Panicked(_));
        let refused = self.refused.iter().filter(is_open);
        let refused = refused.filter_map(|refused| refused.info.as_ref());
        self.loaded.iter().chain(refused)
    }
}

/// A package to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionFile {
    /// The package.
    pub file: PathBuf,
    /// The BLAKE3 hash that the package has to have. Without one, every content is taken.
    pub checksum: Option<String>,
}

impl From<PathBuf> for ExtensionFile {
    fn from(file: PathBuf) -> Self {
        Self {
            file,
            checksum: None,
        }
    }
}

/// Checks whether an editor with the build `editor` can load extensions at all.
pub fn check_editor(editor: Option<&Build>) -> Result<(), ExtensionError> {
    CheckedEditor::new(editor, &EditorExtensions::default()).map(|_| ())
}

/// Loads extensions into an editor.
#[expect(unsafe_code, reason = "The compiler cannot check the libraries.")]
pub trait EditorExtensionAppExt {
    /// Loads the extensions in `packages`, which are `.bext` files, and adds their plugins to the app.
    ///
    /// Libraries are unpacked in the folder `cache`, which has to belong to this user alone. Ones that were
    /// not used for a month are removed from it. `editor` is what `bevy::editor_build!()` returns in the
    /// program of the editor.
    ///
    /// A package and its library are checked before the library is opened. An extension that does not fit
    /// is listed in [`EditorExtensions::refused`].
    ///
    /// With an [`ExtensionStart`] in the app, an extension that has a checksum is left out of later starts
    /// if the editor ends while the extension starts. When extensions without a checksum are loaded too,
    /// nobody is blamed for an end after the loading.
    ///
    /// Call it before the app runs, after the plugins that the extensions build on.
    ///
    /// # Safety
    ///
    /// The code in the libraries has to be trusted. It runs with all rights of the program, and nothing
    /// keeps it from doing what is undefined in Rust. The checks find packages that are damaged or were
    /// built for another editor. They do not protect from an author who means harm, since a library can
    /// claim to be built like the editor.
    unsafe fn load_editor_extensions(
        &mut self,
        packages: impl IntoIterator<Item: Into<ExtensionFile>>,
        cache: Option<&Path>,
        editor: Option<Build>,
    ) -> &mut Self;
}

#[expect(unsafe_code, reason = "The compiler cannot check the libraries.")]
impl EditorExtensionAppExt for App {
    unsafe fn load_editor_extensions(
        &mut self,
        packages: impl IntoIterator<Item: Into<ExtensionFile>>,
        cache: Option<&Path>,
        editor: Option<Build>,
    ) -> &mut Self {
        let packages: Vec<_> = packages.into_iter().map(Into::into).collect();
        let is_used = !packages.is_empty();
        load_all(self, packages, |app, package| {
            // SAFETY: The caller trusts the code in the packages.
            unsafe { load(app, package, cache, editor.as_ref()) }
        });
        if let Some(cache) = cache.filter(|_| is_used) {
            cache::clean(cache, UNUSED);
        }
        self
    }
}

/// Loads each of `packages` with `load` and notes before which one is to blame if the editor ends.
pub(crate) fn load_all(
    app: &mut App,
    packages: Vec<ExtensionFile>,
    mut load: impl FnMut(
        &mut App,
        Result<Package, ExtensionError>,
    ) -> Result<ExtensionInfo, ExtensionError>,
) {
    app.init_resource::<EditorExtensions>();
    let mut opened = Vec::new();
    let is_used = !packages.is_empty();
    for ExtensionFile { file, checksum } in packages {
        let package = Package::open(&file).and_then(|package| match &checksum {
            Some(checksum) if *checksum != package.checksum => {
                Err(ExtensionError::Changed { file: file.clone() })
            }
            _ => Ok(package),
        });
        let info = package.as_ref().ok().map(|package| package.info.clone());
        let id = package.as_ref().ok().filter(|_| checksum.is_some());
        let id = id.map(Package::id);
        let noted = suspect(app, id.as_slice());
        app.add_plugins(Suspects(id.iter().cloned().collect()));
        let result = noted.and_then(|()| load(app, package));
        let is_open = matches!(result, Ok(_) | Err(ExtensionError::Panicked(_)));
        opened.extend(is_open.then_some(id));
        let mut extensions = app.world_mut().resource_mut::<EditorExtensions>();
        match result {
            Ok(info) => {
                info!("Loaded the extension {} {}", info.name, info.version);
                extensions.loaded.push(info);
            }
            Err(error) => {
                let refused = RefusedExtension { file, info, error };
                error!(
                    "The extension {} was not loaded. {}",
                    refused.name(),
                    refused.error
                );
                extensions.refused.push(refused);
            }
        }
    }
    if is_used {
        let all: Option<Vec<_>> = opened.into_iter().collect();
        let all = all.unwrap_or_default();
        let _ = suspect(app, &all);
        app.add_plugins(Suspects(all));
    }
    if app.world().contains_resource::<ExtensionStart>() {
        start::add_systems(app);
    }
}

/// Notes who is to blame if the editor ends from now on, or while the plugins that are added next are
/// finished.
fn suspect(app: &mut App, ids: &[ExtensionId]) -> Result<(), ExtensionError> {
    let Some(mut start) = app.world_mut().get_resource_mut::<ExtensionStart>() else {
        return Ok(());
    };
    let noted = start.suspect(ids);
    noted.map_err(|error| ExtensionError::NoNote(error.to_string()))
}

/// Loads the extension in `package`.
///
/// # Safety
///
/// The code in the package has to be trusted.
#[expect(unsafe_code, reason = "The compiler cannot check the libraries.")]
unsafe fn load(
    app: &mut App,
    package: Result<Package, ExtensionError>,
    cache: Option<&Path>,
    editor: Option<&Build>,
) -> Result<ExtensionInfo, ExtensionError> {
    let editor = CheckedEditor::new(editor, app.world().resource())?;
    let mut package = package?;
    let library = package.unpack(&editor, cache)?;
    // SAFETY: The library was checked for this editor, and the caller trusts its code.
    let add_plugin = unsafe { open(&library) }?;
    add(app, add_plugin)?;
    Ok(package.info)
}

/// Opens the extension in the package `file` like an editor that loads it, but does not add its plugin.
///
/// Its library is unpacked in the folder `cache`, which is for nothing else and is emptied again.
/// `editor` is what `bevy::editor_build!()` returns in the program of the editor.
///
/// # Safety
///
/// The code in the library has to be trusted, see [`EditorExtensionAppExt::load_editor_extensions`]. The
/// system runs the part of it that is for the start of a library.
#[expect(unsafe_code, reason = "The compiler cannot check the libraries.")]
pub unsafe fn check_editor_extension(
    file: &Path,
    cache: Option<&Path>,
    editor: Option<&Build>,
) -> Result<ExtensionInfo, ExtensionError> {
    let none = EditorExtensions::default();
    let editor = CheckedEditor::new(editor, &none)?;
    let mut package = Package::open(file)?;
    let result = package.unpack(&editor, cache).and_then(|library| {
        // SAFETY: The library was checked for this editor, and the caller trusts its code.
        unsafe { open(&library) }.map(|_| ())
    });
    if let Some(cache) = cache {
        cache::clean(cache, Duration::ZERO);
    }
    result.map(|()| package.info)
}

/// The function of an extension that adds its plugin.
pub(crate) type Entry = fn(&mut App);

/// Opens nothing, in an editor without the shared Bevy library.
///
/// # Safety
///
/// It is always safe.
#[cfg(not(feature = "shared"))]
#[expect(
    unsafe_code,
    reason = "It takes the place of the one that opens libraries."
)]
unsafe fn open(_: &crate::package::CheckedLibrary) -> Result<Entry, ExtensionError> {
    Err(ExtensionError::NoSharedBevy)
}

#[cfg(feature = "shared")]
use crate::library::open;

#[cfg(not(feature = "shared"))]
fn add(_: &mut App, _: Entry) -> Result<(), ExtensionError> {
    Err(ExtensionError::NoSharedBevy)
}

#[cfg(feature = "shared")]
fn add(app: &mut App, add_plugin: Entry) -> Result<(), ExtensionError> {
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
