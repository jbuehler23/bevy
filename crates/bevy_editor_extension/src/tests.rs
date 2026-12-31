use alloc::{borrow::ToOwned, string::String, vec::Vec};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU32, Ordering},
};

use bevy_app::App;

use crate::{record, source, Build, EditorExtensionAppExt, EditorExtensions, ExtensionError};
use crate::{ExtensionInfo, RefusedExtension};

/// A folder that is removed when the test ends.
struct TestFolder(PathBuf);

impl TestFolder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = alloc::format!("bevy_editor_extension_{}_{count}", process::id());
        let folder = env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn write(&self, file: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }
}

impl Drop for TestFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FEATURES: &[&str] = &["bevy_ui", "png"];
const RECORD: &[&[&str]] = &[
    &[
        "hello",
        "1.2.0",
        "Ann <ann@example.com>:Bo",
        "Says \"hello\"",
    ],
    &record::BUILD,
    FEATURES,
];
static LIBRARY: [u8; record::length(RECORD)] = record::write(RECORD);

fn editor() -> Build {
    Build::new(&record::BUILD, FEATURES)
}

/// Writes a file that holds the record of an extension but is no library the system can open.
fn extension() -> TestFolder {
    let folder = TestFolder::new();
    let bytes = [b"\x7fELF before".as_slice(), &LIBRARY, b"after"].concat();
    let library = folder.write("built/libhello.so", bytes);
    ExtensionInfo::write(&library, &folder.0).unwrap();
    folder
}

/// Changes the metadata in `folder`.
fn edit(folder: &TestFolder, change: impl Fn(&mut serde_json::Value)) {
    let text = fs::read(folder.0.join(ExtensionInfo::FILE)).unwrap();
    let mut metadata = serde_json::from_slice(&text).unwrap();
    change(&mut metadata);
    folder.write(ExtensionInfo::FILE, metadata.to_string());
}

fn refused_by(folder: &Path, editor: Option<Build>) -> RefusedExtension {
    let mut app = App::new();
    app.load_editor_extensions([folder.to_owned()], editor);
    app.update();
    let mut extensions = app.world_mut().resource_mut::<EditorExtensions>();
    assert!(extensions.loaded.is_empty());
    extensions.refused.pop().unwrap()
}

fn refused(folder: &TestFolder) -> ExtensionError {
    refused_by(&folder.0, Some(editor())).error
}

#[test]
fn writes_and_reads_the_metadata_of_a_library() {
    let folder = extension();
    let info = ExtensionInfo::read(&folder.0).unwrap();
    assert_eq!(info.name, "hello");
    assert_eq!(info.version, "1.2.0");
    assert_eq!(info.authors, ["Ann <ann@example.com>", "Bo"]);
    assert_eq!(info.description, "Says \"hello\"");
    assert_eq!(info.library, "libhello.so");
    assert_eq!(info.build, editor());
    assert_eq!(info.checksum.len(), 64);
}

#[test]
fn a_library_without_the_macro_has_no_metadata() {
    let folder = TestFolder::new();
    let library = folder.write("libother.so", "nothing");
    let error = ExtensionInfo::write(&library, &folder.0).unwrap_err();
    assert_eq!(error, ExtensionError::NoExtension { library });
}

#[test]
fn an_editor_without_the_shared_library_refuses_every_extension() {
    let refused = refused_by(&extension().0, None);
    assert_eq!(refused.name(), "hello");
    assert_eq!(refused.error, ExtensionError::NoSharedBevy);
    let refused = refused_by(&TestFolder::new().0, None);
    assert_eq!(refused.error, ExtensionError::NoSharedBevy);
}

#[test]
fn refuses_a_folder_without_metadata() {
    let folder = TestFolder::new();
    let refused = refused_by(&folder.0, Some(editor()));
    assert_eq!(refused.name(), folder.0.display().to_string());
    assert!(matches!(refused.error, ExtensionError::NoMetadata { .. }));
}

#[test]
fn refuses_damaged_metadata() {
    let folder = extension();
    for text in ["", "{", "{}", "[1]", "{\"format\": 1}", "{\"format\": -1}"] {
        folder.write(ExtensionInfo::FILE, text);
        assert!(matches!(
            refused(&folder),
            ExtensionError::DamagedMetadata { .. }
        ));
    }
    folder.write(ExtensionInfo::FILE, b"\xff\xfe");
    assert!(matches!(
        refused(&folder),
        ExtensionError::DamagedMetadata { .. }
    ));
}

#[test]
fn refuses_metadata_that_points_out_of_its_folder() {
    for library in [
        "../libhello.so",
        "/libhello.so",
        "built/libhello.so",
        "..",
        "",
    ] {
        let folder = extension();
        edit(&folder, |metadata| metadata["library"] = library.into());
        assert!(matches!(
            refused(&folder),
            ExtensionError::DamagedMetadata { .. }
        ));
    }
}

#[test]
fn refuses_metadata_in_another_format() {
    let folder = TestFolder::new();
    folder.write(ExtensionInfo::FILE, "{\"format\": 2, \"new\": true}");
    let error = refused(&folder);
    assert!(matches!(
        error,
        ExtensionError::OtherFormat { format: 2, .. }
    ));
}

#[test]
fn refuses_a_missing_and_a_changed_library() {
    let folder = extension();
    folder.write("libhello.so", "changed");
    let error = refused(&folder);
    assert!(matches!(error, ExtensionError::OtherLibrary { .. }));
    fs::remove_file(folder.0.join("libhello.so")).unwrap();
    let error = refused(&folder);
    assert!(matches!(error, ExtensionError::NoLibrary { .. }));
}

#[test]
fn names_each_part_of_the_build_that_differs() {
    let changes: [(&str, &str, &str); 9] = [
        ("/bevy_version", "9.0.0", "Bevy version"),
        ("/bevy_commit", "0123", "Bevy commit"),
        ("/bevy_changes", "4567", "Uncommitted changes in Bevy"),
        ("/rustc", "rustc 9", "Compiler"),
        ("/rustflags", "-Ctarget-cpu=native", "Compiler flags"),
        ("/target", "other", "Platform"),
        ("/profile/opt_level", "9", "Optimization level"),
        ("/profile/debug_info", "9", "Debug info"),
        ("/profile/panic", "none", "Panic setting"),
    ];
    for (field, value, what) in changes {
        let folder = extension();
        edit(&folder, |metadata| {
            *metadata["build"].pointer_mut(field).unwrap() = value.into();
        });
        let ExtensionError::OtherBuild(differences) = refused(&folder) else {
            panic!("{what} was not refused");
        };
        assert_eq!(differences.len(), 1);
        assert_eq!(differences[0].what, what);
        let message = differences[0].to_string();
        assert!(message.contains(value.trim_matches('"')), "{message}");
    }
}

#[test]
fn names_the_features_that_differ() {
    let folder = extension();
    edit(&folder, |metadata| {
        metadata["build"]["bevy_features"] = ["bevy_ui", "webp"].as_slice().into();
    });
    let message = refused(&folder).to_string();
    let expected = "Bevy features: also png in the editor, also webp in the extension";
    assert!(message.contains(expected), "{message}");
}

#[test]
fn refuses_everything_when_the_shared_library_is_of_another_editor() {
    let editor = Build {
        bevy_changes: Some("other".to_owned()),
        ..editor()
    };
    let error = refused_by(&extension().0, Some(editor)).error;
    assert!(matches!(error, ExtensionError::OtherSharedBevy(_)));
}

#[test]
#[cfg(feature = "shared")]
fn a_library_the_system_cannot_open_is_refused() {
    assert!(matches!(refused(&extension()), ExtensionError::Open(_)));
}

fn git(folder: &TestFolder, arguments: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(&folder.0)
        .args(["-c", "user.name=test", "-c", "user.email=test@example.com"])
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success());
}

fn bevy() -> (TestFolder, PathBuf) {
    let folder = TestFolder::new();
    folder.write("Cargo.toml", "[package]\nname = \"bevy\"\n");
    folder.write("crates/bevy_transform/src/lib.rs", "x, y");
    folder.write("docs/book.md", "text");
    let package = folder.0.join("crates/bevy_editor_extension");
    fs::create_dir_all(&package).unwrap();
    (folder, package)
}

#[test]
fn notices_source_that_is_edited_in_place() {
    let (folder, package) = bevy();
    git(&folder, &["init", "--quiet"]);
    git(&folder, &["add", "."]);
    git(&folder, &["commit", "--quiet", "--message", "first"]);
    let committed = source::read(&package);
    assert_eq!(committed.commit.as_ref().unwrap().len(), 40);
    assert_eq!(committed.changes, None);

    folder.write("docs/book.md", "other text");
    assert_eq!(source::read(&package), committed);

    let mut seen: Vec<Option<String>> = Vec::new();
    for (file, text) in [
        ("crates/bevy_transform/src/lib.rs", "y, x"),
        ("crates/bevy_transform/src/lib.rs", "y, z"),
        ("crates/bevy_transform/src/new.rs", "new"),
    ] {
        folder.write(file, text);
        let edited = source::read(&package);
        assert_eq!(edited.commit, committed.commit);
        assert!(edited.changes.is_some() && !seen.contains(&edited.changes));
        seen.push(edited.changes);
    }

    fs::remove_file(folder.0.join("crates/bevy_transform/src/new.rs")).unwrap();
    folder.write("crates/bevy_transform/src/lib.rs", "x, y");
    assert_eq!(source::read(&package), committed);
}

#[test]
fn notices_changes_in_source_without_a_repository() {
    let (folder, package) = bevy();
    let first = source::read(&package);
    assert!(first.changes.is_some() && first.commit.is_none());
    folder.write("crates/bevy_transform/src/lib.rs", "y, x");
    assert_ne!(source::read(&package).changes, first.changes);
}

#[test]
fn reads_the_commit_of_a_published_package() {
    let folder = TestFolder::new();
    folder.write(
        ".cargo_vcs_info.json",
        "{\n  \"git\": {\n    \"sha1\": \"0a1b\"\n  }\n}",
    );
    let source = source::read(&folder.0);
    assert_eq!(source.commit.as_deref(), Some("0a1b"));
    assert_eq!(source.changes, None);
}
