use alloc::{
    borrow::ToOwned,
    collections::BTreeMap,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{error, fmt};
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    folder::{create_private_folder, is_private, lock_folder, read_own_file, write_file},
    package::{is_name, Package},
    start::Note,
    Build, ExtensionError, ExtensionFile, ExtensionInfo,
};

const PACKAGE: &str = "bext";
const TRUSTED: &str = "trusted.json";
const ENDED: &str = "ended_editor.json";
pub(crate) const STARTS: &str = "starts";

/// The extensions that a user has installed, which of them the user trusts, and which of them were
/// starting when an editor ended.
///
/// Only the user can change what is in its folders. An answer about trust belongs to the content of a
/// package, so a package with other content is not trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionStore {
    packages: PathBuf,
    settings: PathBuf,
}

/// The content of a package, with the name it gives itself.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ExtensionId {
    /// The BLAKE3 hash of the package.
    pub checksum: String,
    /// The name of the extension.
    pub name: String,
    /// The version of the extension.
    pub version: String,
}

/// A package in the folder of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledExtension {
    /// The package.
    pub file: PathBuf,
    /// What is in it.
    pub id: ExtensionId,
    /// Its metadata.
    pub info: ExtensionInfo,
}

/// An extension that is installed or that a project uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedExtension {
    /// The name of the extension.
    pub name: String,
    /// The version that the project names, if it uses the extension.
    pub used: Option<String>,
    /// The package, if there is one that can be read.
    pub installed: Option<InstalledExtension>,
    /// Why the extension cannot be loaded.
    pub obstacle: Option<ExtensionObstacle>,
    /// Whether the user trusts the package.
    pub is_trusted: bool,
    /// The version of another package of this extension that the user trusted before.
    pub trusted_before: Option<String>,
}

/// Why the extension of a project is not loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionObstacle {
    /// It is not installed.
    NotInstalled,
    /// It does not fit the editor, or its package is damaged.
    Unfit(ExtensionError),
    /// The user was not asked yet whether to trust it.
    NotAsked,
    /// The user does not trust it.
    NotTrusted,
    /// An editor ended while the extension was starting.
    EndedEditor,
}

/// Why a package was not installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallError {
    /// The package cannot be read.
    Package(ExtensionError),
    /// Another package of the extension is installed.
    InUse {
        /// The name of the extension.
        name: String,
        /// The version that is installed.
        installed: String,
        /// The version of the package.
        version: String,
    },
    /// The package cannot be written to the folder of the user.
    NotWritten(String),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package(error) => write!(f, "{error}"),
            Self::InUse {
                name,
                installed,
                version,
            } => write!(
                f,
                "{name} {installed} is installed. {name} {version} would replace it."
            ),
            Self::NotWritten(error) => write!(f, "The extension cannot be installed: {error}"),
        }
    }
}

impl error::Error for InstallError {}

/// An answer about an extension.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Answer {
    #[serde(flatten)]
    id: ExtensionId,
    trusted: bool,
    /// Whether another package took the place of this one. The answer no longer counts then.
    #[serde(default)]
    is_replaced: bool,
}

/// An extension that was starting when an editor ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
struct Ended {
    #[serde(flatten)]
    id: ExtensionId,
    /// Whether it is not blamed yet, since that can have had another reason.
    #[serde(default)]
    is_doubtful: bool,
    /// Whether the user was told that it is off.
    #[serde(default)]
    is_told: bool,
}

/// The content of a file with a list.
#[derive(Serialize, Deserialize)]
struct Listed<T> {
    extensions: Vec<T>,
}

impl ExtensionStore {
    /// Keeps packages in the folder `packages` and the answers about trust in the folder `settings`. Both
    /// are created when something is written, and are for nothing else.
    pub fn new(packages: impl Into<PathBuf>, settings: impl Into<PathBuf>) -> Self {
        Self {
            packages: packages.into(),
            settings: settings.into(),
        }
    }

    /// The folder with the packages.
    pub fn packages(&self) -> &Path {
        &self.packages
    }

    /// Lists the installed extensions and the ones that a project uses, with the versions it names in
    /// `used`. Tells for each whether an editor with the build `editor` can load it.
    pub fn list(
        &self,
        used: &[(String, String)],
        editor: Option<&Build>,
    ) -> io::Result<Vec<ListedExtension>> {
        let mut found = BTreeMap::new();
        for file in self.files()? {
            let name = file.file_stem().unwrap_or_default();
            let name = name.to_string_lossy().into_owned();
            found.insert(name.clone(), read_installed(file, &name));
        }
        let answers = self.answers();
        let ended = self.ended_editor();
        let mut names: Vec<_> = used.iter().map(|(name, _)| name).collect();
        names.extend(found.keys().filter(|name| {
            let is_used = used.iter().any(|(used, _)| used == *name);
            !is_used
        }));
        let list = names.into_iter().map(|name| {
            let used = used.iter().find(|(used, _)| used == name);
            let installed = found.get(name).cloned();
            let obstacle = match &installed {
                None => Some(ExtensionObstacle::NotInstalled),
                Some(Err(error)) => Some(ExtensionObstacle::Unfit(error.clone())),
                Some(Ok(installed)) => obstacle(installed, editor, &answers, &ended),
            };
            let installed = installed.and_then(Result::ok);
            let checksum = installed.as_ref().map(|installed| &installed.id.checksum);
            let is_this = |answer: &&Answer| Some(&answer.id.checksum) == checksum;
            let mut trusted = answers.iter().filter(|answer| answer.trusted);
            let is_trusted = trusted.clone().any(|it| is_this(&it) && !it.is_replaced);
            let before = trusted.find(|it| it.id.name == *name && !is_this(it));
            let before = before.map(|answer| answer.id.version.clone());
            ListedExtension {
                name: name.clone(),
                used: used.map(|(_, version)| version.clone()),
                trusted_before: before.filter(|_| installed.is_some()),
                installed,
                obstacle,
                is_trusted,
            }
        });
        Ok(list.collect())
    }

    /// Copies the package `file` to the folder of the user. That does not make it trusted, and it can be for
    /// another editor. Unless `replace` is set, another package of the same extension stays.
    pub fn install(&self, file: &Path, replace: bool) -> Result<InstalledExtension, InstallError> {
        let not_written = |error: io::Error| InstallError::NotWritten(error.to_string());
        let package = Package::open(file).map_err(InstallError::Package)?;
        let _lock = self.lock().map_err(not_written)?;
        let id = package.id();
        let mut replaced = None;
        for other in self.files().map_err(not_written)? {
            let name = other.file_stem().unwrap_or_default().to_string_lossy();
            if !name.eq_ignore_ascii_case(&id.name) {
                continue;
            }
            let installed = read_installed(other.clone(), &name);
            let is_same = installed
                .as_ref()
                .is_ok_and(|installed| installed.id.checksum == id.checksum);
            if !is_same && !replace {
                return Err(InstallError::InUse {
                    name: id.name.clone(),
                    installed: installed.map_or_else(|_| "?".to_owned(), |found| found.id.version),
                    version: id.version.clone(),
                });
            }
            replaced = Some((other, installed.ok().filter(|_| !is_same)));
        }
        let place = self.packages.join(format!("{}.{PACKAGE}", id.name));
        write_file(&place, &package.bytes).map_err(not_written)?;
        if let Some((other, installed)) = replaced {
            if other != place && !is_same_file(&other, &place) {
                fs::remove_file(other).map_err(not_written)?;
            }
            if let Some(installed) = installed {
                self.replace(&installed.id).map_err(not_written)?;
            }
        }
        Ok(InstalledExtension {
            file: place,
            id,
            info: package.info,
        })
    }

    /// Removes the package of the extension `name` and forgets the answers about it.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        if !is_name(name) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let _lock = self.lock()?;
        let file = self.packages.join(format!("{name}.{PACKAGE}"));
        let installed = read_installed(file.clone(), name);
        fs::remove_file(file)?;
        self.change_answers(|answers| answers.retain(|answer| answer.id.name != name))?;
        match installed {
            Ok(installed) => self.pardon(&installed.id.checksum),
            Err(_) => Ok(()),
        }
    }

    /// Notes whether the user trusts the package `id`. Only call it with an answer that the user gave in a
    /// window.
    pub fn answer(&self, id: &ExtensionId, trusted: bool) -> io::Result<()> {
        let _lock = self.lock()?;
        self.change_answers(|answers| {
            answers.retain(|answer| answer.id.checksum != id.checksum && answer.id.name != id.name);
            answers.push(Answer {
                id: id.clone(),
                trusted,
                is_replaced: false,
            });
        })
    }

    /// Lets an extension start again that was starting when an editor ended.
    pub fn try_again(&self, checksum: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        self.pardon(checksum)
    }

    /// The extensions that are off since an editor ended, without the ones in
    /// [`set_told`](Self::set_told).
    pub fn untold(&self) -> Vec<ExtensionId> {
        let ended = self.ended_editor().into_iter();
        let untold = ended.filter(|ended| !ended.is_doubtful && !ended.is_told);
        untold.map(|ended| ended.id).collect()
    }

    /// Notes that the user was told that these extensions are off.
    pub fn set_told(&self, ids: &[ExtensionId]) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut all = self.ended_editor();
        for ended in &mut all {
            ended.is_told |= ids.contains(&ended.id);
        }
        write_list(&self.packages, ENDED, all)
    }

    /// Notes that another package takes the place of `id`.
    fn replace(&self, id: &ExtensionId) -> io::Result<()> {
        self.change_answers(|answers| {
            answers.retain(|answer| answer.trusted || answer.id.checksum != id.checksum);
            for answer in answers {
                answer.is_replaced |= answer.id.checksum == id.checksum;
            }
        })?;
        self.pardon(&id.checksum)
    }

    fn change_answers(&self, change: impl FnOnce(&mut Vec<Answer>)) -> io::Result<()> {
        let old = self.answers();
        let mut answers = old.clone();
        change(&mut answers);
        match answers == old {
            true => Ok(()),
            false => write_list(&self.settings, TRUSTED, answers),
        }
    }

    fn pardon(&self, checksum: &str) -> io::Result<()> {
        let old = self.ended_editor();
        let mut ended = old.clone();
        ended.retain(|ended| ended.id.checksum != checksum);
        match ended == old {
            true => Ok(()),
            false => write_list(&self.packages, ENDED, ended),
        }
    }

    fn answers(&self) -> Vec<Answer> {
        read_list(&self.settings, TRUSTED)
    }

    fn ended_editor(&self) -> Vec<Ended> {
        read_list(&self.packages, ENDED)
    }

    /// Blames the extensions in notes that are left over.
    pub(crate) fn blame(&self, notes: Vec<Note>) -> io::Result<()> {
        if notes.iter().all(|note| note.suspects.is_empty()) {
            return Ok(());
        }
        let mut all = self.ended_editor();
        for Note { suspects, runs } in notes {
            for id in suspects {
                match all.iter_mut().find(|known| known.id == id) {
                    Some(known) => known.is_doubtful = false,
                    None => all.push(Ended {
                        id,
                        is_doubtful: runs,
                        is_told: false,
                    }),
                }
            }
        }
        write_list(&self.packages, ENDED, all)
    }

    /// Takes back the doubts about extensions that have started.
    pub(crate) fn acquit(&self, ids: &[ExtensionId]) -> io::Result<()> {
        let is_acquitted = |ended: &Ended| ended.is_doubtful && ids.contains(&ended.id);
        if !self.ended_editor().iter().any(is_acquitted) {
            return Ok(());
        }
        let _lock = self.lock()?;
        let mut all = self.ended_editor();
        all.retain(|ended| !is_acquitted(ended));
        write_list(&self.packages, ENDED, all)
    }

    /// Keeps other editors from changing something while the file exists.
    pub(crate) fn lock(&self) -> io::Result<File> {
        lock_folder(&self.packages)
    }

    /// The packages in the folder.
    fn files(&self) -> io::Result<Vec<PathBuf>> {
        if !is_private(&self.packages)? {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        for entry in fs::read_dir(&self.packages)? {
            let file = entry?.path();
            if file.extension().is_some_and(|end| end == PACKAGE) {
                files.push(file);
            }
        }
        files.sort();
        Ok(files)
    }
}

impl ListedExtension {
    /// The package to load, if the project uses the extension and nothing is in the way.
    pub fn to_load(&self) -> Option<ExtensionFile> {
        let installed = self.installed.as_ref()?;
        (self.used.is_some() && self.obstacle.is_none()).then(|| ExtensionFile {
            file: installed.file.clone(),
            checksum: Some(installed.id.checksum.clone()),
        })
    }
}

fn obstacle(
    installed: &InstalledExtension,
    editor: Option<&Build>,
    answers: &[Answer],
    ended: &[Ended],
) -> Option<ExtensionObstacle> {
    let build = editor.ok_or(ExtensionError::NoSharedBevy);
    let fits = build.and_then(|editor| installed.info.library_for(editor));
    if let Err(error) = fits {
        return Some(ExtensionObstacle::Unfit(error));
    }
    let checksum = &installed.id.checksum;
    let mut answers = answers.iter();
    match answers.find(|answer| answer.id.checksum == *checksum && !answer.is_replaced) {
        None => return Some(ExtensionObstacle::NotAsked),
        Some(answer) if !answer.trusted => return Some(ExtensionObstacle::NotTrusted),
        Some(_) => {}
    }
    let mut ended = ended.iter().filter(|ended| !ended.is_doubtful);
    let is_ended = ended.any(|ended| ended.id.checksum == *checksum);
    is_ended.then_some(ExtensionObstacle::EndedEditor)
}

fn read_installed(file: PathBuf, name: &str) -> Result<InstalledExtension, ExtensionError> {
    let package = Package::open(&file)?;
    let id = package.id();
    if id.name != name {
        return Err(ExtensionError::Damaged {
            error: format!("it is the extension {}", id.name),
            file,
        });
    }
    Ok(InstalledExtension {
        file,
        id,
        info: package.info,
    })
}

/// Whether both are one file, which has two names where uppercase letters are the same as lowercase ones.
fn is_same_file(one: &Path, other: &Path) -> bool {
    let real = |path: &Path| fs::canonicalize(path).ok();
    real(one).is_some_and(|one| Some(one) == real(other))
}

/// Reads a list. One that is damaged or that another user could have changed counts as empty.
fn read_list<T: for<'a> Deserialize<'a>>(folder: &Path, name: &str) -> Vec<T> {
    let text = read_own_file(folder, name).unwrap_or_default();
    serde_json::from_slice(&text).map_or_else(|_| Vec::new(), |Listed { extensions }| extensions)
}

/// Writes a list. A file that cannot be read as one is kept under another name.
fn write_list<T: Serialize>(folder: &Path, name: &str, extensions: Vec<T>) -> io::Result<()> {
    create_private_folder(folder)?;
    let file = folder.join(name);
    if let Ok(text) = fs::read(&file)
        && serde_json::from_slice::<Listed<serde_json::Value>>(&text).is_err()
    {
        fs::rename(&file, folder.join(format!("{name}.damaged")))?;
    }
    let mut text = serde_json::to_string_pretty(&Listed { extensions })
        .map_err(|error| io::Error::other(error.to_string()))?;
    text.push('\n');
    write_file(&file, text.as_bytes())
}
