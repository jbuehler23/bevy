//! Writes a copy of an extension's manifest that takes Bevy and its settings from the editor.

use alloc::collections::BTreeSet;
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::Context;
use toml::{Table, Value};

use super::{
    crates::{Crate, Crates},
    editor::Editor,
};
use crate::external_cli::cargo::metadata::{Dependency, Metadata, Package};

const BEVY_REPOSITORY: &str = "https://github.com/bevyengine/bevy";
const CRATES_IO: &str = "crates-io";

/// The folder in the target folder for everything that is written here. The names of packages have no dot,
/// so that other files in it have one.
const FOLDER: &str = "bevy-extension";

/// A package in the target folder that is built in place of the author's. It has links to the author's
/// files and a manifest of its own.
pub(super) struct Project {
    pub(super) folder: PathBuf,
    /// The configuration of Cargo with the settings of the editor.
    pub(super) settings: PathBuf,
}

/// Keeps others from packing in the same target folder while it exists.
pub(super) struct Turn {
    _lock: File,
}

impl Turn {
    /// Waits until nobody else packs in the folder `target`.
    #[expect(clippy::print_stderr, reason = "This tells what the program does.")]
    pub(super) fn wait(target: &Path) -> anyhow::Result<Self> {
        let folder = target.join(FOLDER);
        fs::create_dir_all(&folder)?;
        anyhow::ensure!(
            fs::symlink_metadata(&folder)?.is_dir(),
            "{} is a link",
            folder.display()
        );
        let mut options = OpenOptions::new();
        let options = options.write(true).create(true).truncate(false);
        let lock = options.open(folder.join(".lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                eprintln!(
                    "Waiting for another `bevy extension pack` in {}",
                    target.display()
                );
                lock.lock()?;
            }
            Err(TryLockError::Error(error)) => {
                return Err(error).context("cannot lock the target folder");
            }
        }
        Ok(Self { _lock: lock })
    }
}

impl Project {
    /// Writes the package into a new folder. `features` are turned on in addition to the ones that the author asks for.
    pub(super) fn write(
        metadata: &Metadata,
        package: &Package,
        editor: &Editor,
        crates: &Crates,
        features: &[(Crate, Vec<&str>)],
    ) -> anyhow::Result<Self> {
        let source = package.folder()?;
        let place = metadata.target_directory.join(FOLDER);
        let folder = place.join(&package.name);
        let read = |file: PathBuf| match fs::read_to_string(&file) {
            Ok(text) => {
                let table = text.parse::<Table>();
                table.with_context(|| format!("cannot read {}", file.display()))
            }
            Err(_) => Ok(Table::new()),
        };
        let author = metadata.workspace_root.join("Cargo.lock");
        let own = folder.join("Cargo.lock");
        let author = read(if author.exists() { author } else { own.clone() })?;
        let lock_file = lock_file(editor.lock_file.parse()?, author);

        match fs::remove_dir_all(&folder) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(error).with_context(|| format!("cannot remove {}", folder.display()));
            }
            _ => fs::create_dir(&folder)?,
        }
        let mut manifest = manifest(package, crates, features)?;
        let author = read(metadata.workspace_root.join("Cargo.toml"))?;
        let patches = patches(&author, &metadata.workspace_root, package, crates);
        manifest.insert("patch".into(), patches.into());
        write_new(&folder.join("Cargo.toml"), toml::to_string(&manifest)?)?;
        write_new(&own, toml::to_string(&lock_file)?)?;
        link_files(source, &folder, &metadata.target_directory)?;

        let settings = place.join(format!("{}.settings.toml", package.name));
        write_new(&settings, toml::to_string(&editor.settings()?)?)?;
        Ok(Self { folder, settings })
    }
}

/// Writes a file in place of the one that is there. A link is replaced and not followed.
pub(super) fn write_new(path: &Path, content: impl AsRef<[u8]>) -> anyhow::Result<()> {
    let write = || {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut options = OpenOptions::new();
        let mut file = options.write(true).create_new(true).open(path)?;
        file.write_all(content.as_ref())
    };
    write().with_context(|| format!("cannot write {}", path.display()))
}

impl Package {
    pub(super) fn folder(&self) -> anyhow::Result<&Path> {
        self.manifest_path
            .parent()
            .context("the manifest is in no folder")
    }
}

/// Links everything in the folder `source` except what is written anew.
fn link_files(source: &Path, folder: &Path, target: &Path) -> anyhow::Result<()> {
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_left_out = ["Cargo.toml", "Cargo.lock", ".git", "target"]
            .iter()
            .any(|other| name == *other);
        if !is_left_out && entry.path() != target {
            link(&entry.path(), &folder.join(name))?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn link(file: &Path, link: &Path) -> anyhow::Result<()> {
    std::os::unix::fs::symlink(file, link)
        .with_context(|| format!("cannot link to {}", file.display()))
}

#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> anyhow::Result<()> {
    anyhow::bail!("extensions cannot be packed on this system yet")
}

/// Writes the manifest of the package with the dependencies from the same places as the editor's.
fn manifest(
    package: &Package,
    crates: &Crates,
    features: &[(Crate, Vec<&str>)],
) -> anyhow::Result<Table> {
    let folder = package.folder()?;
    let file = |path: &Path| {
        path.strip_prefix(folder)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    };
    let target = |kind: &str| {
        let mut targets = package.targets.iter();
        targets.find(|target| target.kind.iter().any(|other| other == kind))
    };
    let library = target("cdylib").with_context(|| {
        format!(
            "{} is no extension, because its library has another crate type. Add this to its Cargo.toml:\n\n\
            [lib]\ncrate-type = [\"cdylib\"]\n",
            package.name
        )
    })?;

    let mut about = Table::from_iter([
        ("name".to_owned(), Value::from(package.name.clone())),
        ("version".to_owned(), package.version.clone().into()),
        ("edition".to_owned(), package.edition.clone().into()),
        ("authors".to_owned(), package.authors.clone().into()),
    ]);
    let description = package.description.clone().unwrap_or_default();
    about.insert("description".into(), description.into());
    for other in ["autobins", "autoexamples", "autotests", "autobenches"] {
        about.insert(other.into(), false.into());
    }
    let build = target("custom-build").map(|target| Value::from(file(&target.src_path)));
    about.insert("build".into(), build.unwrap_or(false.into()));
    let license_file = package.license_file.as_deref().map(file);
    let readme = package.readme.as_deref().map(file);
    for (name, value) in [
        ("documentation", &package.documentation),
        ("homepage", &package.homepage),
        ("license", &package.license),
        ("license-file", &license_file),
        ("links", &package.links),
        ("readme", &readme),
        ("repository", &package.repository),
        ("rust-version", &package.rust_version),
    ] {
        if let Some(value) = value {
            about.insert(name.into(), value.clone().into());
        }
    }
    about.insert("keywords".into(), package.keywords.clone().into());
    about.insert("categories".into(), package.categories.clone().into());
    if !package.metadata.is_null() {
        about.insert("metadata".into(), Value::try_from(&package.metadata)?);
    }

    let mut manifest = Table::new();
    let library = Table::from_iter([
        ("name".to_owned(), Value::from(library.name.clone())),
        ("path".to_owned(), file(&library.src_path).into()),
        ("crate-type".to_owned(), vec!["cdylib"].into()),
    ]);
    manifest.insert("package".into(), about.into());
    manifest.insert("lib".into(), library.into());
    manifest.insert(
        "features".into(),
        Table::try_from(&package.features)?.into(),
    );
    manifest.insert(
        "workspace".into(),
        Table::from_iter([("resolver".to_owned(), "3".into())]).into(),
    );

    for dependency in &package.dependencies {
        let kind = match dependency.kind.as_deref() {
            None => "dependencies",
            Some("build") => "build-dependencies",
            Some(_) => continue,
        };
        let parent = match &dependency.target {
            Some(platforms) => table(table(&mut manifest, "target"), platforms),
            None => &mut manifest,
        };
        let name = dependency.rename.as_ref().unwrap_or(&dependency.name);
        table(parent, kind).insert(name.clone(), self::dependency(dependency, crates).into());
    }
    for (index, (found, features)) in features.iter().enumerate() {
        let mut dependency = found.source().map(source).unwrap_or_default();
        dependency.insert("package".into(), found.name().into());
        dependency.insert("version".into(), format!("={}", found.version()).into());
        dependency.insert("default-features".into(), false.into());
        dependency.insert("features".into(), features.clone().into());
        let name = format!("bevy-editor-{index}");
        table(&mut manifest, "dependencies").insert(name, dependency.into());
    }
    Ok(manifest)
}

/// The table `name` in `parent`, which is added when it is missing.
fn table<'a>(parent: &'a mut Table, name: &str) -> &'a mut Table {
    let entry = parent.entry(name).or_insert_with(|| Table::new().into());
    if !entry.is_table() {
        *entry = Table::new().into();
    }
    entry.as_table_mut().expect("the entry is a table")
}

fn dependency(dependency: &Dependency, crates: &Crates) -> Table {
    let mut from_editor = crates.other_sources();
    let from_editor = from_editor.find(|(found, _)| found.name() == dependency.name);
    let mut features: BTreeSet<&str> = dependency.features.iter().map(String::as_str).collect();
    let mut default_features = dependency.uses_default_features;
    let mut version = dependency.req.clone();
    if let Some(bevy) = crates.bevy().filter(|bevy| bevy.name() == dependency.name) {
        features.extend(crates.features(bevy));
        default_features = false;
        version = format!("={}", bevy.version());
    }

    let mut written = match (from_editor, &dependency.source, &dependency.path) {
        (Some((found, place)), ..) => {
            version = format!("={}", found.version());
            source(place)
        }
        (None, _, Some(path)) => Table::from_iter([(
            "path".to_owned(),
            path.to_string_lossy().into_owned().into(),
        )]),
        (None, Some(place), None) => match place.strip_prefix("git+") {
            Some(repository) => source(repository),
            None => Table::new(),
        },
        (None, None, None) => Table::new(),
    };
    if let Some(registry) = &dependency.registry {
        written.insert("registry-index".into(), registry.clone().into());
    }
    written.insert("package".into(), dependency.name.clone().into());
    written.insert("version".into(), version.into());
    written.insert("optional".into(), dependency.optional.into());
    written.insert("default-features".into(), default_features.into());
    let features: Vec<_> = features.into_iter().collect();
    written.insert("features".into(), features.into());
    written
}

/// Writes a folder, or a repository such as `https://example.com/repository?branch=main#0a1b2c3d`, as
/// the source of a dependency.
fn source(place: &str) -> Table {
    if !place.contains("://") {
        return Table::from_iter([("path".to_owned(), place.into())]);
    }
    let place = place.split('#').next().unwrap_or_default();
    let (url, reference) = place.split_once('?').unwrap_or((place, ""));
    let mut source = Table::from_iter([("git".to_owned(), url.into())]);
    if let Some((kind, name)) = reference.split_once('=') {
        source.insert(kind.to_owned(), decode(name).into());
    }
    source
}

/// Replaces the escapes in a part of a URL.
fn decode(text: &str) -> String {
    let mut parts = text.split('%');
    let mut decoded = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let escape = part
            .get(..2)
            .and_then(|code| u8::from_str_radix(code, 16).ok());
        match escape {
            Some(byte) => {
                decoded.push(byte);
                decoded.extend(&part.as_bytes()[2..]);
            }
            None => {
                decoded.push(b'%');
                decoded.extend(part.as_bytes());
            }
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// Collects the patches of the author and adds some that take the crates of Bevy from where the editor
/// has them, for every dependency that asks for them on crates.io or in a repository.
fn patches(author: &Table, folder: &Path, package: &Package, crates: &Crates) -> Table {
    let mut patches = Table::new();
    let names: BTreeSet<_> = crates
        .other_sources()
        .map(|(found, _)| found.name())
        .collect();
    let is_from_editor = |name: &str, patch: &Value| {
        let package = patch.get("package").and_then(Value::as_str);
        names.contains(package.unwrap_or(name))
    };
    let mut places = BTreeSet::from([CRATES_IO.to_owned(), BEVY_REPOSITORY.to_owned()]);
    for dependency in &package.dependencies {
        let repository = dependency
            .source
            .as_deref()
            .and_then(|source| source.strip_prefix("git+"));
        if let Some(repository) = repository.filter(|_| names.contains(&*dependency.name)) {
            places.extend(repository.split('?').next().map(str::to_owned));
        }
    }
    for (place, entries) in author
        .get("patch")
        .and_then(Value::as_table)
        .into_iter()
        .flatten()
    {
        for (name, patch) in entries.as_table().into_iter().flatten() {
            if is_from_editor(name, patch) {
                places.insert(place.clone());
                continue;
            }
            let mut patch = patch.clone();
            if let Some(path) = patch.get_mut("path") {
                let absolute = folder.join(path.as_str().unwrap_or_default());
                *path = absolute.to_string_lossy().into_owned().into();
            }
            table(&mut patches, place).insert(name.clone(), patch);
        }
    }
    for place in places {
        for (found, from) in crates.other_sources() {
            if !is_same_repository(&place, from) {
                table(&mut patches, &place).insert(found.name().to_owned(), source(from).into());
            }
        }
    }
    patches
}

/// Whether Cargo takes both for one repository, which cannot be patched with itself.
fn is_same_repository(one: &str, other: &str) -> bool {
    plain_url(one) == plain_url(other)
}

/// The part of a URL that is the same for all forms that Cargo takes for one repository.
pub(super) fn plain_url(url: &str) -> String {
    let url = url.split(['?', '#']).next().unwrap_or_default();
    let url = url.to_lowercase();
    let url = url.trim_end_matches('/');
    url.strip_suffix(".git").unwrap_or(url).to_owned()
}

/// Takes the versions of the editor, and the author's for crates that the editor does not have.
fn lock_file(mut editor: Table, author: Table) -> Table {
    fn packages(lock_file: &Table) -> impl Iterator<Item = &Value> {
        let packages = lock_file.get("package").and_then(Value::as_array);
        packages.into_iter().flatten()
    }
    fn name_and_release(package: &Value) -> Option<(String, String)> {
        let text = |key| package.get(key).and_then(Value::as_str);
        Some((text("name")?.to_owned(), compatible(text("version")?)))
    }
    let known: BTreeSet<_> = packages(&editor).filter_map(name_and_release).collect();
    let is_new =
        |package: &&Value| name_and_release(package).is_some_and(|found| !known.contains(&found));
    let new: Vec<_> = packages(&author).filter(is_new).cloned().collect();
    if let Some(packages) = editor.get_mut("package").and_then(Value::as_array_mut) {
        packages.extend(new);
    }
    editor
}

/// The part of a version that is the same for compatible versions.
fn compatible(version: &str) -> String {
    let numbers: Vec<_> = version.split(['.', '-', '+']).take(3).collect();
    let first = numbers.iter().position(|number| *number != "0");
    numbers[..first.map_or(numbers.len(), |first| first + 1)].join(".")
}

#[cfg(test)]
mod tests {
    use super::{super::tests::TestFolder, *};

    const CRATES: &str = "0editor v0.0.0 (/bevy/editor)\t
1bevy v0.20.0 (https://example.com/bevy?branch=a%2Fb#0a1b2c3d)\tdefault,png
2bevy_math v0.20.0 (https://example.com/bevy?branch=a%2Fb#0a1b2c3d)\t
2syn v2.0.0\tfull
";
    const BEVY: &str = "https://example.com/bevy?branch=a%2Fb#0a1b2c3d";

    fn crates() -> Crates<'static> {
        Crates::parse(CRATES, Some(BEVY)).unwrap()
    }

    fn package(dependencies: &str) -> Package {
        let text = format!(
            r#"{{
                "homepage": "https://example.com", "license": "MIT", "rust_version": "1.99",
                "repository": "https://example.com/hello", "documentation": "https://example.com/docs",
                "license_file": "LICENSE", "keywords": ["a"], "categories": ["b"], "metadata": {{"c": [1]}},
                "name": "hello", "version": "0.1.0", "edition": "2024", "authors": ["Ann"],
                "description": null, "readme": null, "links": null, "features": {{"default": []}},
                "manifest_path": "/hello/Cargo.toml",
                "targets": [{{"name": "hello", "kind": ["cdylib"], "src_path": "/hello/src/lib.rs"}}],
                "dependencies": [{dependencies}]
            }}"#
        );
        serde_json::from_str(&text).unwrap()
    }

    fn dependency_text(name: &str, more: &str) -> String {
        format!(
            r#"{{
                "name": "{name}", "rename": null, "req": "^1", "kind": null, "target": null,
                "optional": false, "uses_default_features": true, "features": ["own"], {more}
            }}"#
        )
    }

    fn toml(text: &str) -> Table {
        text.parse().unwrap()
    }

    #[test]
    fn takes_bevy_and_its_features_from_the_editor() {
        for source in [
            r#""source": "registry+https://github.com/rust-lang/crates.io-index""#,
            r#""source": "git+https://github.com/bevyengine/bevy""#,
            r#""source": null, "path": "/other/bevy""#,
        ] {
            let package = package(&dependency_text("bevy", source));
            let manifest = manifest(&package, &crates(), &[]).unwrap();
            let expected = toml(
                "git = 'https://example.com/bevy'\nbranch = 'a/b'\npackage = 'bevy'\nversion = '=0.20.0'\n\
                optional = false\ndefault-features = false\nfeatures = ['default', 'own', 'png']",
            );
            assert_eq!(manifest["dependencies"]["bevy"], expected.into());
            assert_eq!(manifest["lib"]["path"].as_str(), Some("src/lib.rs"));
        }
    }

    #[test]
    fn keeps_other_dependencies() {
        let texts = [
            dependency_text(
                "one",
                r#""source": "registry+https://github.com/rust-lang/crates.io-index""#,
            ),
            dependency_text("two", r#""source": "git+https://example.com/two?rev=0a1b""#),
            dependency_text("three", r#""source": null, "path": "/three""#),
        ];
        let manifest = manifest(&package(&texts.join(",")), &crates(), &[]).unwrap();
        let dependencies = &manifest["dependencies"];
        assert_eq!(dependencies["one"]["version"].as_str(), Some("^1"));
        assert!(dependencies["one"].get("git").is_none());
        let git = &dependencies["two"]["git"];
        assert_eq!(git.as_str(), Some("https://example.com/two"));
        assert_eq!(dependencies["two"]["rev"].as_str(), Some("0a1b"));
        assert_eq!(dependencies["three"]["path"].as_str(), Some("/three"));
        assert_eq!(
            dependencies["three"]["default-features"].as_bool(),
            Some(true)
        );
    }

    #[test]
    fn turns_on_features_that_only_the_editor_has() {
        let crates = crates();
        let extension = CRATES.replace("\tfull", "\t");
        let extension = Crates::parse(&extension, Some(BEVY)).unwrap();
        let missing = crates.differences(&extension).missing;
        let manifest = manifest(&package(""), &crates, &missing).unwrap();
        let expected = toml(
            "package = 'syn'\nversion = '=2.0.0'\ndefault-features = false\nfeatures = ['full']",
        );
        assert_eq!(manifest["dependencies"]["bevy-editor-0"], expected.into());
    }

    #[test]
    fn leaves_out_dependencies_of_tests() {
        let source = r#""source": null, "path": "/one""#;
        let of_kind = |name: &str, kind: &str| {
            dependency_text(name, source)
                .replace(r#""kind": null"#, &format!(r#""kind": "{kind}""#))
        };
        let dependencies = [of_kind("one", "dev"), of_kind("two", "build")].join(",");
        let manifest = manifest(&package(&dependencies), &crates(), &[]).unwrap();
        assert!(manifest.get("dependencies").is_none());
        assert!(manifest.get("dev-dependencies").is_none());
        let build = manifest["build-dependencies"].as_table().unwrap();
        assert_eq!(build.keys().collect::<Vec<_>>(), ["two"]);
    }

    #[test]
    fn describes_the_package_like_its_author() {
        let mut package = package("");
        package.readme = Some("README.md".into());
        let manifest = manifest(&package, &crates(), &[]).unwrap();
        let expected = toml(
            "name = 'hello'\nversion = '0.1.0'\nedition = '2024'\nauthors = ['Ann']\ndescription = ''\n\
            autobins = false\nautoexamples = false\nautotests = false\nautobenches = false\nbuild = false\n\
            homepage = 'https://example.com'\nlicense = 'MIT'\nlicense-file = 'LICENSE'\n\
            repository = 'https://example.com/hello'\ndocumentation = 'https://example.com/docs'\n\
            rust-version = '1.99'\nreadme = 'README.md'\nkeywords = ['a']\ncategories = ['b']\n\
            metadata.c = [1]",
        );
        assert_eq!(manifest["package"], expected.into());
    }

    #[test]
    #[cfg(unix)]
    fn writes_nothing_into_the_folder_of_the_author() {
        let folder = TestFolder::new("author");
        let mut package = package("");
        package.manifest_path = folder.0.join("Cargo.toml");
        let metadata = Metadata {
            packages: Vec::new(),
            workspace_root: folder.0.clone(),
            target_directory: folder.0.join("build"),
        };
        fs::write(&package.manifest_path, "").unwrap();
        let files = [
            "hello.settings.toml",
            "src/lib.rs",
            ".git/HEAD",
            "target/file",
        ];
        for file in files {
            folder.write(file, "the author's");
        }
        let editor = super::super::editor::tests::editor(CRATES);
        let crates = crates();
        let write = || Project::write(&metadata, &package, &editor, &crates, &[]);
        let _turn = Turn::wait(&metadata.target_directory).unwrap();
        let project = write().unwrap();
        let names = || {
            let entries = fs::read_dir(&project.folder).unwrap().flatten();
            let names = entries.map(|entry| entry.file_name().into_string().unwrap());
            names.collect::<BTreeSet<_>>()
        };
        let written = ["Cargo.lock", "Cargo.toml", "hello.settings.toml", "src"];
        assert_eq!(names(), written.map(str::to_owned).into());

        let own = project.settings.clone();
        fs::remove_file(&own).unwrap();
        let link = |file: &Path| std::os::unix::fs::symlink(folder.0.join("src/lib.rs"), file);
        link(&own).unwrap();
        fs::remove_file(project.folder.join("Cargo.toml")).unwrap();
        link(&project.folder.join("Cargo.toml")).unwrap();
        folder.write("late.rs", "the author's");
        fs::write(project.folder.join("late.rs"), "in the way").unwrap();
        write().unwrap();
        assert!(names().contains("late.rs"));
        assert!(fs::read_to_string(&own)
            .unwrap()
            .contains("[profile.release]"));
        for file in files.iter().chain(&["late.rs"]) {
            let text = fs::read_to_string(folder.0.join(file)).unwrap();
            assert_eq!(text, "the author's", "{file}");
        }
    }

    #[test]
    fn only_one_packs_at_a_time() {
        let folder = TestFolder::new("turn");
        let turn = Turn::wait(&folder.0).unwrap();
        let lock = File::open(folder.0.join(FOLDER).join(".lock")).unwrap();
        assert!(matches!(lock.try_lock(), Err(TryLockError::WouldBlock)));
        drop(turn);
        assert!(lock.try_lock().is_ok());
    }

    #[test]
    fn a_library_of_another_type_is_no_extension() {
        let mut package = package("");
        package.targets[0].kind = vec!["lib".to_owned()];
        let error = manifest(&package, &crates(), &[]).unwrap_err();
        assert!(error.to_string().contains("cdylib"), "{error}");
    }

    #[test]
    fn patches_every_place_that_bevy_is_asked_for() {
        let author = toml(
            "[patch.crates-io]\nother = { path = 'other' }\nbevy_math = { path = 'math' }\n\
            [patch.'https://example.com/fork']\nbevy = { path = 'bevy' }",
        );
        let own = dependency_text("bevy", r#""source": "git+https://example.com/bevy.git""#);
        let patches = patches(&author, Path::new("/hello"), &package(&own), &crates());
        let places: Vec<_> = patches.keys().map(String::as_str).collect();
        assert_eq!(
            places,
            [CRATES_IO, "https://example.com/fork", BEVY_REPOSITORY]
        );
        for place in places {
            let git = &patches[place]["bevy_math"]["git"];
            assert_eq!(git.as_str(), Some("https://example.com/bevy"));
        }
        let path = &patches[CRATES_IO]["other"]["path"];
        assert_eq!(path.as_str(), Some("/hello/other"));
    }

    #[test]
    fn locks_the_versions_of_the_editor() {
        let editor = toml(
            "version = 4\n[[package]]\nname = 'glam'\nversion = '0.34.2'\n\
            [[package]]\nname = 'syn'\nversion = '2.0.1'",
        );
        let author = toml(
            "version = 4\n[[package]]\nname = 'glam'\nversion = '0.34.5'\n\
            [[package]]\nname = 'syn'\nversion = '1.0.0'\n[[package]]\nname = 'own'\nversion = '0.1.0'",
        );
        let lock_file = lock_file(editor, author);
        let packages = lock_file["package"].as_array().unwrap();
        let versions: Vec<_> = packages
            .iter()
            .map(|package| {
                (
                    package["name"].as_str().unwrap(),
                    package["version"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            versions,
            [
                ("glam", "0.34.2"),
                ("syn", "2.0.1"),
                ("syn", "1.0.0"),
                ("own", "0.1.0")
            ]
        );
    }

    #[test]
    fn compatible_versions_have_the_same_first_number() {
        assert_eq!(compatible("1.2.3"), "1");
        assert_eq!(compatible("0.20.0-dev"), "0.20");
        assert_eq!(compatible("0.0.3"), "0.0.3");
    }
}
