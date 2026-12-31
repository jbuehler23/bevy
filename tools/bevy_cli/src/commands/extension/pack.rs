//! Builds an extension for an editor and packs it.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
};

use anyhow::Context;
use serde_json::Value;

use super::{
    args::PackArgs,
    crates::{Causes, Crates, TREE, TREE_WITH_FEATURES},
    editor::Editor,
    package::{self, About},
    project::{write_new, Project, Turn},
    settings::configurations,
    sources::{self, ExtensionCrate},
};
use crate::external_cli::{
    cargo::{
        self,
        metadata::{all_packages, metadata, Metadata, Package},
    },
    rustup::find_toolchain,
    CommandExt,
};

/// The variable that `bevy::editor_extension!` reads the crates of the extension from.
const CRATES: &str = "BEVY_EXTENSION_CRATES";

/// Builds the extension in a folder with the Bevy, the settings and the crates of an editor, and writes
/// a `.bext` file that the editor could open.
#[expect(clippy::print_stdout, reason = "This is the program's answer.")]
#[expect(clippy::print_stderr, reason = "This tells what the program does.")]
pub(super) fn pack(args: &PackArgs) -> anyhow::Result<()> {
    let folder = fs::canonicalize(&args.folder)
        .with_context(|| format!("there is no folder {}", args.folder.display()))?;
    let editor = Editor::ask(&args.editor)?;
    check_bevy(&editor)?;
    editor.check_configurations(&configurations(&folder)?)?;
    let (compiler, toolchain) =
        find_toolchain(editor.record("/rustc")?, &folder, args.auto_install())?;
    let target = editor.record("/target")?;
    anyhow::ensure!(
        compiler.host == target,
        "the editor is for {target}, and this computer builds for {}",
        compiler.host
    );
    let cargo = || {
        let mut command = CommandExt::new(cargo::program());
        command.current_dir(&folder);
        if toolchain.is_some() {
            command.env("RUSTUP_TOOLCHAIN", toolchain.as_deref());
        }
        with_settings(&mut command, &editor);
        command
    };

    let mut metadata = metadata(&mut cargo())?;
    let target_folder = &mut metadata.target_directory;
    *target_folder = fs::create_dir_all(&*target_folder)
        .and_then(|()| fs::canonicalize(&*target_folder))
        .with_context(|| format!("cannot use the folder {}", target_folder.display()))?;
    let _turn = Turn::wait(target_folder)?;
    let package = find_package(&metadata, &folder)?;
    let project = fit(&metadata, package, &editor, cargo)?;
    let crates = || {
        let manifest = project.folder.join("Cargo.toml");
        let all = all_packages(&mut cargo(), &manifest, target)?;
        sources::crates(&all, &project.folder, &editor.bevy)
    };
    let built_from = crates()?;
    sources::check(&editor.states, &built_from)?;

    eprintln!("Building {} {}", package.name, package.version);
    let library = build(&project, &metadata, &editor, &built_from, &mut cargo())?;
    let bytes = fs::read(&library).with_context(|| format!("cannot read {}", library.display()))?;
    let record = package::read_record(&bytes).with_context(|| {
        format!(
            "{} is not an extension. It has no `bevy::editor_extension!`",
            package.name
        )
    })?;
    let differences = package::differences(&editor.build, &record["build"]);
    anyhow::ensure!(
        differences.is_empty(),
        "the extension was built, but does not fit the editor:\n  {}",
        differences.join("\n  ")
    );
    anyhow::ensure!(
        built_from == crates()?,
        "the files of a dependency changed while {} was built. Pack it again",
        package.name
    );

    let about = About {
        name: &package.name,
        version: &package.version,
        authors: &package.authors,
        description: package.description.as_deref().unwrap_or_default(),
    };
    let library_name = library.file_name().unwrap_or_default().to_string_lossy();
    let mut files = package::files(&about, target, &library_name, bytes, record)?;
    files.extend(extra_files(package)?);
    let output = args.output.as_ref().unwrap_or(&metadata.target_directory);
    let file = output.join(format!("{}-{}.bext", package.name, package.version));
    let not_written = || format!("cannot write {}", file.display());
    fs::create_dir_all(output).with_context(not_written)?;
    let new = file.with_added_extension(format!("{}.new", process::id()));
    let result = write_new(&new, package::zip(files)?)
        .and_then(|()| Editor::check(&args.editor, &new))
        .and_then(|()| fs::rename(&new, &file).with_context(not_written));
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result?;
    println!("{}", file.display());
    Ok(())
}

/// Checks that the Bevy in a folder is still the one the editor was built from.
fn check_bevy(editor: &Editor) -> anyhow::Result<()> {
    let folder = &editor.bevy;
    if folder.contains("://") || folder == "crates.io" {
        return Ok(());
    }
    anyhow::ensure!(
        Path::new(folder).is_dir(),
        "the editor was built from the Bevy in {folder}, which is not on this computer. Only an editor \
        with a Bevy from a repository or crates.io takes extensions from elsewhere"
    );
    let git = Command::new("git")
        .args(["-C", folder, "rev-parse", "HEAD"])
        .output();
    let commit = git.map(|git| String::from_utf8_lossy(&git.stdout).trim().to_owned());
    let built = editor.record("/bevy_commit").unwrap_or_default();
    if let Ok(commit) = commit
        && !built.is_empty()
        && !commit.is_empty()
    {
        anyhow::ensure!(
            commit == built,
            "the editor was built from commit {built} of Bevy, and {folder} is now at {commit}. Build the \
            editor again"
        );
    }
    Ok(())
}

/// Gives Cargo the variables that the editor was built with, and no others that change how it builds.
fn with_settings(command: &mut CommandExt, editor: &Editor) {
    let others = [
        "CARGO_BUILD_INCREMENTAL",
        "CARGO_BUILD_RUSTFLAGS",
        "CARGO_BUILD_TARGET",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_INCREMENTAL",
        "RUSTFLAGS",
    ];
    for (name, _) in env::vars_os() {
        let text = name.to_string_lossy();
        if text.starts_with("CARGO_PROFILE_") || others.contains(&&*text) {
            command.env(&name, None::<&str>);
        }
    }
    let variables = editor.environment.iter();
    for (name, value) in variables.filter(|(name, _)| !name.starts_with("CARGO_PROFILE_")) {
        command.env(name, Some(value));
    }
}

fn find_package<'a>(metadata: &'a Metadata, folder: &Path) -> anyhow::Result<&'a Package> {
    let package = metadata
        .packages
        .iter()
        .find(|package| package.folder().is_ok_and(|other| other == folder))
        .with_context(|| format!("there is no package in {}", folder.display()))?;
    anyhow::ensure!(
        package
            .dependencies
            .iter()
            .any(|other| other.name == "bevy"),
        "{} is no extension, because it does not depend on `bevy`",
        package.name
    );
    Ok(package)
}

/// Writes the package that is built, and checks that its crates are those of the editor.
fn fit(
    metadata: &Metadata,
    package: &Package,
    editor: &Editor,
    cargo: impl Fn() -> CommandExt,
) -> anyhow::Result<Project> {
    let source = Some(editor.bevy.as_str()).filter(|source| *source != "crates.io");
    let shared =
        Crates::parse(&editor.crates, source).context("cannot read the editor's crates")?;
    let tree = |project: &Project, arguments: &[&str]| {
        let mut command = cargo();
        command.args(["tree", "--manifest-path"]);
        command.arg(project.folder.join("Cargo.toml"));
        String::from_utf8(command.args(arguments).output()?).context("Cargo did not write UTF-8")
    };

    let mut project = Project::write(metadata, package, editor, &shared, &[])?;
    let mut text = tree(&project, &TREE)?;
    let missing = shared.differences(&Crates::parse(&text, source)?).missing;
    if !missing.is_empty() {
        project = Project::write(metadata, package, editor, &shared, &missing)?;
        text = tree(&project, &TREE)?;
    }
    let differences = shared.differences(&Crates::parse(&text, source)?);
    if !differences.is_empty() {
        let features = tree(&project, &TREE_WITH_FEATURES)?;
        let list = differences.describe(&shared, &Causes::parse(&features)?);
        anyhow::bail!(
            "{} does not fit the editor. They share crates, which must be the same in both:\n  {}\n\
            Change the dependencies of the extension, or use an editor that is built with the same",
            package.name,
            list.join("\n  ")
        );
    }
    Ok(project)
}

/// Compiles the library and returns where it is.
fn build(
    project: &Project,
    metadata: &Metadata,
    editor: &Editor,
    crates: &[ExtensionCrate],
    cargo: &mut CommandExt,
) -> anyhow::Result<PathBuf> {
    let manifest = project.folder.join("Cargo.toml");
    cargo.env(CRATES, Some(serde_json::to_string(crates)?));
    cargo.args(["build", "--profile", &editor.profile]);
    cargo.args(["--message-format", "json-render-diagnostics"]);
    cargo.arg("--manifest-path").arg(&manifest);
    cargo.arg("--target-dir").arg(&metadata.target_directory);
    cargo.arg("--config").arg(&project.settings);
    if !editor.platform.is_empty() {
        cargo.args(["--target", &editor.platform]);
    }
    let messages = cargo.output()?;
    let messages = String::from_utf8_lossy(&messages);
    find_library(&messages, &manifest).context("Cargo built no library")
}

/// Finds the library of the package with this manifest in the messages of `cargo build`.
fn find_library(messages: &str, manifest: &Path) -> Option<PathBuf> {
    messages
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["manifest_path"].as_str().map(Path::new) == Some(manifest))
        .filter(|message| message["target"]["kind"][0] == "cdylib")
        .find_map(|message| Some(message["filenames"][0].as_str()?.into()))
}

/// Reads the icon and the readme of the package, if it has them.
fn extra_files(package: &Package) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let folder = package.folder()?;
    let icons = ["icon.png", "icon.svg"].map(|icon| (icon, folder.join(icon)));
    let readme = package
        .readme
        .iter()
        .map(|readme| ("README.md", folder.join(readme)));
    icons
        .into_iter()
        .chain(readme)
        .filter(|(_, file)| file.is_file())
        .map(|(name, file)| {
            let bytes =
                fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
            Ok((name.to_owned(), bytes))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_library_in_the_messages_of_cargo() {
        let messages = r#"
{"reason":"compiler-artifact","manifest_path":"/bevy/Cargo.toml","target":{"kind":["cdylib"]},"filenames":["/other.so"]}
{"reason":"compiler-artifact","manifest_path":"/hello/Cargo.toml","target":{"kind":["custom-build"]},"filenames":["/build"]}
{"reason":"compiler-artifact","manifest_path":"/hello/Cargo.toml","target":{"kind":["cdylib"]},"filenames":["/libhello.so"]}
{"reason":"build-finished","success":true}"#;
        let find = |manifest: &str| find_library(messages, Path::new(manifest));
        assert_eq!(find("/hello/Cargo.toml"), Some("/libhello.so".into()));
        assert_eq!(find("/missing/Cargo.toml"), None);
    }
}
