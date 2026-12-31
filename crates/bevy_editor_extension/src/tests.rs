use alloc::{
    borrow::ToOwned,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use std::{
    env, fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::{self, Command},
    sync::atomic::{AtomicU32, Ordering},
};

use bevy_app::App;
use core::time::Duration;

use serde_json::{json, Value};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

use crate::{
    cache,
    package::{read, CheckedEditor, Package},
    record::{self, About, Record},
    source, Build, EditorExtensionAppExt, EditorExtensions, ExtensionError, ExtensionInfo,
    RefusedExtension,
};

mod store;

/// A folder that is removed when the test ends.
struct TestFolder(PathBuf);

impl TestFolder {
    fn new() -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let name = format!("bevy_editor_extension_{}_{count}", process::id());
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
const CRATES: &str =
    r#"[{"name":"common","version":"0.1.0","source":"0a","content":"files of common"}]"#;
const ABOUT: About = About {
    name: "hello",
    version: "1.2.0",
    features: FEATURES,
    crates: Some(CRATES),
};
static RECORD: [u8; record::length(&ABOUT)] = record::write(&ABOUT);

fn editor() -> Build {
    Build::new(&record::BUILD, FEATURES)
}

fn library_with(record: &[u8]) -> Vec<u8> {
    [b"\x7fELF is not a library ", record, b" the end"].concat()
}

fn library() -> Vec<u8> {
    library_with(&RECORD)
}

fn library_name() -> String {
    format!("libraries/{}/libhello.so", editor().target)
}

fn checksum(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_string()
}

/// The metadata of an extension with the [`library`].
fn metadata() -> Value {
    let editor = editor();
    let mut metadata = json!({
        "format": 1,
        "name": "hello",
        "version": "1.2.0",
        "authors": ["Ann <ann@example.com>", "Bo"],
        "description": "Says \"hello\"",
        "builds": {},
    });
    metadata["builds"][&editor.target] = json!({
        "library": library_name(),
        "checksum": checksum(&library()),
        "build": editor,
        "crates": serde_json::from_str::<Value>(CRATES).unwrap(),
    });
    metadata
}

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let options = SimpleFileOptions::default();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn package(metadata: &Value) -> Vec<u8> {
    package_of(metadata, &library())
}

fn package_of(metadata: &Value, library: &[u8]) -> Vec<u8> {
    let metadata = metadata.to_string();
    zip(&[
        (ExtensionInfo::FILE, metadata.as_bytes()),
        (&library_name(), library),
    ])
}

/// A package whose metadata has the checksum of `library`.
fn package_with_library(library: &[u8]) -> Vec<u8> {
    let metadata = changed(|metadata| build(metadata)["checksum"] = checksum(library).into());
    package_of(&metadata, library)
}

/// A good package with one more file, whose name is `written` in the bytes.
fn package_with_name(written: &str) -> Vec<u8> {
    let name = "x".repeat(written.len());
    let metadata = metadata().to_string();
    let bytes = zip(&[
        (ExtensionInfo::FILE, metadata.as_bytes()),
        (&library_name(), &library()),
        (&name, b"text"),
    ]);
    replace(&bytes, name.as_bytes(), written.as_bytes())
}

fn replace(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    let mut count = 0;
    for index in 0..=bytes.len() - old.len() {
        if bytes[index..].starts_with(old) {
            bytes[index..index + old.len()].copy_from_slice(new);
            count += 1;
        }
    }
    assert!(count > 0);
    bytes
}

fn refused_by(package: &[u8], editor: Option<Build>) -> RefusedExtension {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package);
    refused_file(file, &folder.0.join("cache"), editor)
}

fn refused_file(file: PathBuf, cache: &Path, editor: Option<Build>) -> RefusedExtension {
    refused_in(&mut App::new(), file, Some(cache), editor)
}

#[expect(
    unsafe_code,
    reason = "The function that loads extensions trusts them."
)]
fn refused_in(
    app: &mut App,
    file: PathBuf,
    cache: Option<&Path>,
    editor: Option<Build>,
) -> RefusedExtension {
    let loaded = app.world().get_resource::<EditorExtensions>();
    let loaded = loaded.map_or(0, |extensions| extensions.loaded.len());
    // SAFETY: The libraries in these tests have no code.
    unsafe { app.load_editor_extensions([file], cache, editor) };
    app.update();
    let mut extensions = app.world_mut().resource_mut::<EditorExtensions>();
    assert_eq!(extensions.loaded.len(), loaded);
    extensions.refused.pop().unwrap()
}

fn refused(package: &[u8]) -> ExtensionError {
    refused_by(package, Some(editor())).error
}

/// Whether nothing is wrong with a package but that its library has no code.
fn is_opened(error: &ExtensionError) -> bool {
    if cfg!(feature = "shared") {
        matches!(error, ExtensionError::Open(_))
    } else {
        *error == ExtensionError::NoSharedBevy
    }
}

/// What is wrong with a damaged package.
fn damage(package: &[u8]) -> String {
    match refused(package) {
        ExtensionError::Damaged { error, .. } => error,
        other => panic!("the package was refused for another reason: {other:?}"),
    }
}

fn changed(change: impl FnOnce(&mut Value)) -> Value {
    let mut metadata = metadata();
    change(&mut metadata);
    metadata
}

fn build(metadata: &mut Value) -> &mut Value {
    &mut metadata["builds"][&editor().target]
}

#[test]
fn the_record_of_a_library_is_the_json_of_its_build() {
    let start = RECORD.iter().position(|byte| *byte == b'{').unwrap();
    let (json, end) = RECORD[start..].split_at(RECORD.len() - start - 1);
    assert_eq!(end, [0]);
    let json: Value = serde_json::from_slice(json).unwrap();
    assert_eq!(json["build"], serde_json::to_value(editor()).unwrap());
    assert_eq!(json["name"], "hello");
    assert_eq!(json["version"], "1.2.0");
    assert_eq!(json["crates"][0]["name"], "common");
}

#[test]
fn finds_the_one_record_in_a_library() {
    let record = Record::find(&library()).unwrap();
    assert_eq!(record.build, editor());
    assert_eq!(record.crates[0].content, "files of common");
    assert_eq!(Record::find(b"\x7fELF is not a library"), None);
    assert_eq!(Record::find(&[RECORD, RECORD].concat()), None);
    assert_eq!(Record::find(&RECORD[..RECORD.len() / 2]), None);
}

#[test]
fn a_library_that_was_not_packed_has_no_whole_record() {
    const ABOUT: About = About {
        crates: None,
        ..self::ABOUT
    };
    let record: [u8; record::length(&ABOUT)] = record::write(&ABOUT);
    assert_eq!(Record::find(&record), None);
    let error = damage(&package_with_library(&library_with(&record)));
    assert!(error.contains("no build record"), "{error}");
}

/// A package with changes that are in the record of the library, and in the metadata if `is_described`.
fn package_with_record(is_described: bool, change: impl Fn(&mut Value)) -> Vec<u8> {
    let start = RECORD.iter().position(|byte| *byte == b'{').unwrap();
    let mut record: Value = serde_json::from_slice(&RECORD[start..RECORD.len() - 1]).unwrap();
    change(&mut record);
    let bytes = [&RECORD[..start], record.to_string().as_bytes(), &[0]].concat();
    let library = library_with(&bytes);
    let metadata = changed(|metadata| {
        let entry = build(metadata);
        entry["checksum"] = checksum(&library).into();
        if is_described {
            entry["build"] = record["build"].clone();
            entry["crates"] = record["crates"].clone();
        }
    });
    package_of(&metadata, &library)
}

#[test]
fn refuses_a_library_that_was_built_otherwise_than_its_metadata_says() {
    assert!(is_opened(&refused(&package_with_record(false, |_| {}))));
    let error = refused(&package_with_record(false, |record| {
        record["build"]["rustc"] = "rustc 9".into();
    }));
    let ExtensionError::OtherBuild(differences) = error else {
        panic!("the library was not refused for its compiler: {error:?}");
    };
    assert_eq!(differences[0].what, "Compiler");
    assert_eq!(differences[0].extension, "rustc 9");
}

#[test]
fn refuses_a_library_that_is_not_the_described_one() {
    type Change = fn(&mut Value);
    let changes: [Change; 3] = [
        |record| record["name"] = "other".into(),
        |record| record["version"] = "9.0.0".into(),
        |record| record["crates"][0]["content"] = "other files".into(),
    ];
    for change in changes {
        let error = refused(&package_with_record(false, change));
        assert!(
            matches!(error, ExtensionError::OtherLibrary { .. }),
            "{error:?}"
        );
    }
}

fn app_with(info: ExtensionInfo) -> App {
    let mut app = App::new();
    let mut extensions = EditorExtensions::default();
    extensions.loaded.push(info);
    app.insert_resource(extensions);
    app
}

fn info(change: impl FnOnce(&mut Value)) -> ExtensionInfo {
    serde_json::from_value(changed(change)).unwrap()
}

#[test]
fn refuses_an_extension_that_is_loaded() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let cache = folder.0.join("cache");
    let mut app = app_with(info(|metadata| build(metadata)["crates"] = json!([])));
    let refused = refused_in(&mut app, file.clone(), Some(&cache), Some(editor()));
    assert_eq!(refused.error, ExtensionError::LoadedTwice);
    assert!(!cache.exists());

    let mut app = app_with(info(|metadata| metadata["name"] = "other".into()));
    let refused = refused_in(&mut app, file, Some(&cache), Some(editor()));
    assert!(is_opened(&refused.error), "{:?}", refused.error);
}

#[test]
fn refuses_a_crate_that_a_loaded_extension_has_in_another_state() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let cache = folder.0.join("cache");
    let other = |field: &'static str| {
        info(|metadata| {
            metadata["name"] = "other".into();
            build(metadata)["crates"][0]["content"] = "other files".into();
            build(metadata)["crates"][0][field] = "9".into();
        })
    };
    let expected = ExtensionError::OtherCrate {
        name: "common".into(),
        version: "0.1.0".into(),
        extension: "other".into(),
    };
    let mut app = app_with(other("content"));
    let refused = refused_in(&mut app, file.clone(), Some(&cache), Some(editor()));
    assert_eq!(refused.error, expected);
    let message = refused.error.to_string();
    assert!(message.contains("`common 0.1.0`"), "{message}");

    for field in ["name", "version", "source"] {
        let mut app = app_with(other(field));
        let refused = refused_in(&mut app, file.clone(), Some(&cache), Some(editor()));
        assert!(is_opened(&refused.error), "{:?}", refused.error);
    }

    let mut app = App::new();
    let mut extensions = EditorExtensions::default();
    extensions.refused.push(RefusedExtension {
        file: "other.bext".into(),
        info: Some(other("content")),
        error: ExtensionError::Panicked("no".to_owned()),
    });
    app.insert_resource(extensions);
    let refused = refused_in(&mut app, file, Some(&cache), Some(editor()));
    assert_eq!(refused.error, expected);
}

#[test]
fn refuses_a_crate_that_the_editor_has_in_another_state() {
    let package = package(&metadata());
    let own = info(|_| {}).builds.into_values().next().unwrap().crates;
    let refused_by = |change: fn(&mut crate::ExtensionCrate)| {
        let mut crates = own.clone();
        change(&mut crates[0]);
        let editor = Build { crates, ..editor() };
        refused_by(&package, Some(editor)).error
    };
    let error = refused_by(|found| found.content = "other files".into());
    let expected = ExtensionError::OtherCrateInEditor {
        name: "common".into(),
        version: "0.1.0".into(),
    };
    assert_eq!(error, expected);
    assert!(error.to_string().contains("`common 0.1.0`"), "{error}");
    let others: [fn(&mut crate::ExtensionCrate); 2] = [
        |_| {},
        |found| {
            found.source = "elsewhere".into();
            found.content = "other files".into();
        },
    ];
    for change in others {
        let error = refused_by(change);
        assert!(is_opened(&error), "{error:?}");
    }
}

#[test]
fn reads_the_metadata_of_a_package() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let info = ExtensionInfo::read(&file).unwrap();
    assert_eq!(info.name, "hello");
    assert_eq!(info.version, "1.2.0");
    assert_eq!(info.authors, ["Ann <ann@example.com>", "Bo"]);
    assert_eq!(info.description, "Says \"hello\"");
    assert_eq!(info.library_for(&editor()).unwrap().build, editor());
}

fn unpack(file: &Path, cache: &Path) -> Result<(), ExtensionError> {
    let (editor, none) = (editor(), EditorExtensions::default());
    let editor = CheckedEditor::new(Some(&editor), &none)?;
    let mut package = Package::open(file)?;
    package.unpack(&editor, Some(cache)).map(|_| ())
}

/// A package, a cache folder and the place of the library in it.
fn unpacked() -> (TestFolder, PathBuf, PathBuf, PathBuf) {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let cache = folder.0.join("cache");
    let path = cache.join(checksum(&library())).join("libhello.so");
    unpack(&file, &cache).unwrap();
    (folder, file, cache, path)
}

#[test]
fn unpacks_a_library_once_and_again_when_it_was_changed() {
    let (_folder, file, cache, library) = unpacked();
    assert_eq!(fs::read(&library).unwrap(), self::library());
    let written = fs::metadata(&library).unwrap().modified().unwrap();
    unpack(&file, &cache).unwrap();
    let modified = fs::metadata(&library).unwrap().modified().unwrap();
    assert_eq!(modified, written);
    fs::write(&library, "changed").unwrap();
    unpack(&file, &cache).unwrap();
    assert_eq!(fs::read(&library).unwrap(), self::library());
    let files = fs::read_dir(library.parent().unwrap()).unwrap();
    assert_eq!(files.count(), 1);
}

#[test]
fn does_not_wait_forever_for_a_locked_cache() {
    let (_folder, package, cache, _) = unpacked();
    let lock = crate::folder::lock_folder(&cache).unwrap();
    let error = unpack(&package, &cache).unwrap_err().to_string();
    assert!(error.contains("locked the folder for too long"), "{error}");
    drop(lock);
    unpack(&package, &cache).unwrap();
}

#[test]
fn unpacks_nothing_without_a_folder() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let refused = refused_in(&mut App::new(), file, None, Some(editor()));
    assert_eq!(refused.error, ExtensionError::NoCacheFolder);
}

#[test]
#[cfg(unix)]
fn only_this_user_can_change_unpacked_libraries() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (folder, file, cache, library) = unpacked();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let entry = library.parent().unwrap();
    assert_eq!([mode(&cache), mode(entry)], [0o700; 2]);
    assert_eq!(mode(&library) & 0o077, 0);

    for path in [&cache, entry, &library] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o777)).unwrap();
    }
    unpack(&file, &cache).unwrap();
    assert_eq!([mode(&cache), mode(entry)], [0o700; 2]);
    assert_eq!(mode(&library) & 0o077, 0);

    let other = folder.write("other.so", self::library());
    fs::remove_file(&library).unwrap();
    symlink(&other, &library).unwrap();
    unpack(&file, &cache).unwrap();
    assert!(fs::symlink_metadata(&library).unwrap().is_file());

    let link = folder.0.join("link");
    symlink(&cache, &link).unwrap();
    let error = unpack(&file, &link).unwrap_err();
    assert!(error.to_string().contains("it is a link"), "{error}");
}

#[test]
#[cfg(unix)]
fn a_folder_of_another_user_is_not_used() {
    use std::os::unix::fs::MetadataExt;
    let (_folder, file, ..) = unpacked();
    let shared = env::temp_dir();
    let own = fs::metadata(&file).unwrap().uid();
    if fs::metadata(&shared).unwrap().uid() != own {
        let error = unpack(&file, &shared).unwrap_err();
        assert!(error.to_string().contains("another user"), "{error}");
    }
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn make_old(folder: &Path, age: Duration) {
    let time = std::time::SystemTime::now() - age;
    fs::File::open(folder).unwrap().set_modified(time).unwrap();
}

/// Runs `clean` until `is_clean`. A program that another test starts can hold the lock for a moment.
fn clean_until(is_clean: impl Fn() -> bool, clean: impl Fn()) {
    for _ in 0..100 {
        clean();
        if is_clean() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the folder is not cleaned");
}

#[test]
fn removes_libraries_that_are_not_used() {
    let (_folder, file, cache, library) = unpacked();
    let entry = library.parent().unwrap();
    let new = entry.join("1-1.new");
    fs::write(&new, "not written to the end").unwrap();
    let kept = cache.join("notes");
    fs::create_dir(&kept).unwrap();
    let clean = || cache::clean(&cache, DAY);
    clean_until(|| !new.exists(), clean);
    assert!(library.exists());

    make_old(entry, 2 * DAY);
    unpack(&file, &cache).unwrap();
    let used = fs::metadata(entry).unwrap().modified().unwrap();
    assert!(used.elapsed().unwrap() < DAY);
    fs::write(&new, "").unwrap();
    clean_until(|| !new.exists(), clean);
    assert!(library.exists());

    make_old(entry, 2 * DAY);
    make_old(&kept, 2 * DAY);
    let in_use = cache::Cache::open(&cache).unwrap();
    clean();
    assert!(library.exists());
    drop(in_use);
    clean_until(|| !entry.exists(), clean);
    assert!(kept.exists());
}

#[test]
fn loading_removes_old_libraries() {
    let (_folder, file, cache, library) = unpacked();
    let [old, recent] = ["0", "1"].map(|digit| cache.join(digit.repeat(64)));
    fs::create_dir(&old).unwrap();
    fs::create_dir(&recent).unwrap();
    make_old(&old, 40 * DAY);
    make_old(&recent, 20 * DAY);
    let load = || {
        let refused = refused_file(file.clone(), &cache, Some(editor()));
        assert!(is_opened(&refused.error), "{:?}", refused.error);
    };
    clean_until(|| !old.exists(), load);
    assert!(recent.exists() && library.exists());
}

#[test]
#[expect(
    unsafe_code,
    reason = "The function that opens extensions trusts them."
)]
fn a_check_leaves_nothing_behind() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let cache = folder.0.join("cache");
    let editor = editor();
    let check = || {
        // SAFETY: The library has no code.
        let result = unsafe { crate::check_editor_extension(&file, Some(&cache), Some(&editor)) };
        assert!(is_opened(&result.unwrap_err()));
    };
    let is_empty = || {
        let mut entries = fs::read_dir(&cache).unwrap().flatten();
        entries.all(|entry| entry.path().is_file())
    };
    clean_until(is_empty, check);
}

#[test]
fn unpacks_nothing_for_another_editor() {
    let folder = TestFolder::new();
    let metadata = changed(|metadata| build(metadata)["build"]["rustc"] = "other".into());
    let file = folder.write("hello.bext", package(&metadata));
    let cache = folder.0.join("cache");
    let refused = refused_file(file, &cache, Some(editor()));
    assert!(matches!(refused.error, ExtensionError::OtherBuild(_)));
    assert!(!cache.exists());
}

#[test]
fn names_a_cache_folder_that_cannot_be_written() {
    let folder = TestFolder::new();
    let file = folder.write("hello.bext", package(&metadata()));
    let cache = folder.write("cache", "a file");
    let refused = refused_file(file, &cache, Some(editor()));
    assert!(matches!(refused.error, ExtensionError::Unpack { .. }));
}

#[test]
fn an_editor_without_the_shared_library_refuses_every_extension() {
    let refused = refused_by(&package(&metadata()), None);
    assert_eq!(refused.name(), "hello");
    assert_eq!(refused.error, ExtensionError::NoSharedBevy);
    assert_eq!(refused_by(b"", None).error, ExtensionError::NoSharedBevy);
}

#[test]
fn refuses_a_missing_file_and_a_folder() {
    let folder = TestFolder::new();
    let missing = folder.0.join("missing.bext");
    let refused = refused_file(missing.clone(), &folder.0, Some(editor()));
    assert_eq!(refused.name(), missing.display().to_string());
    assert!(matches!(refused.error, ExtensionError::NoPackage { .. }));
    let refused = refused_file(folder.0.clone(), &folder.0, Some(editor()));
    assert!(
        matches!(
            refused.error,
            ExtensionError::NoPackage { .. } | ExtensionError::Damaged { .. }
        ),
        "{:?}",
        refused.error
    );
}

#[test]
fn refuses_a_file_that_is_no_package() {
    for bytes in [b"".as_slice(), b"text", b"PK\x05\x06", &[0; 100]] {
        let error = damage(bytes);
        assert!(error.contains("invalid Zip archive"), "{error}");
    }
    let error = damage(&zip(&[("other", b"text")]));
    assert!(error.contains("no file \"extension.json\""), "{error}");
}

#[test]
fn refuses_damaged_metadata() {
    for (text, reason) in [
        (b"".as_slice(), "EOF"),
        (b"{", "EOF"),
        (b"{}", "missing field `format`"),
        (b"[1]", "expected a string"),
        (b"{\"format\": 1}", "missing field `name`"),
        (b"{\"format\": -1}", "expected u32"),
        (b"\xff\xfe", "expected value"),
    ] {
        let error = damage(&zip(&[(ExtensionInfo::FILE, text)]));
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn refuses_names_outside_of_the_package() {
    for name in [
        "../evil",
        "a/../../evil",
        "/tmp/evil",
        "a//evil",
        "./evil",
        "..",
        "..\\evil",
        "C:\\evil",
        "C:evil",
        "a\0evil",
    ] {
        let error = damage(&package_with_name(name));
        assert!(error.contains("is not the name of a file"), "{error}");
    }
    let good = refused(&package_with_name("a/good"));
    assert!(is_opened(&good), "{good:?}");
}

#[test]
fn refuses_two_files_with_one_name() {
    let name = library_name();
    let bytes = replace(
        &package_with_name(&name.replace("hello", "helln")),
        b"helln",
        b"hello",
    );
    let error = damage(&bytes);
    assert!(error.contains("duplicate"), "{error}");
}

#[test]
fn refuses_links() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    let library = library_name();
    writer.start_file(ExtensionInfo::FILE, options).unwrap();
    writer.write_all(metadata().to_string().as_bytes()).unwrap();
    writer.add_symlink(library, "/etc/passwd", options).unwrap();
    let error = damage(&writer.finish().unwrap().into_inner());
    assert!(error.contains("not a plain file"), "{error}");
}

fn positions(bytes: &[u8], signature: &[u8]) -> Vec<usize> {
    let starts = |index: &usize| bytes[*index..].starts_with(signature);
    (0..bytes.len()).filter(starts).collect()
}

const LOCAL: &[u8] = b"PK\x03\x04";
const CENTRAL: &[u8] = b"PK\x01\x02";

/// Writes `value` into both headers of the file `index`, at these places.
fn with_header(bytes: &[u8], index: usize, local: usize, central: usize, value: &[u8]) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    for (signature, offset) in [(LOCAL, local), (CENTRAL, central)] {
        let start = positions(&bytes, signature)[index] + offset;
        bytes[start..start + value.len()].copy_from_slice(value);
    }
    bytes
}

#[test]
fn refuses_files_that_overlap() {
    let inner = zip(&[("inner", b"text")]);
    let inner = &inner[..positions(&inner, CENTRAL)[0]];
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let metadata = metadata().to_string();
    for (name, bytes) in [
        (ExtensionInfo::FILE, metadata.as_bytes()),
        (&library_name(), &library()),
        ("outer", inner),
    ] {
        writer.start_file(name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer
        .start_file("inner", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"text").unwrap();
    let mut bytes = writer.finish().unwrap().into_inner();
    let good = refused(&bytes);
    assert!(is_opened(&good), "{good:?}");

    let inside = u32::try_from(positions(&bytes, LOCAL)[3]).unwrap();
    let offset = positions(&bytes, CENTRAL)[3] + 42;
    bytes[offset..offset + 4].copy_from_slice(&inside.to_le_bytes());
    let error = damage(&bytes);
    assert!(error.contains("overlapping"), "{error}");
}

#[test]
fn refuses_encrypted_files() {
    let bytes = package_with_name("a/good");
    let encrypted = with_header(&bytes, 2, 6, 8, &[1, 0]);
    let error = damage(&encrypted);
    assert!(error.contains("\"a/good\" is not a plain file"), "{error}");
}

#[test]
fn refuses_files_that_are_too_large_or_too_many() {
    let spaces = vec![b' '; 2 << 20];
    let error = damage(&zip(&[(ExtensionInfo::FILE, &spaces)]));
    assert!(error.contains("larger than 1048576"), "{error}");

    let names: Vec<_> = (0..1001).map(|index| index.to_string()).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), b"".as_slice()))
        .collect();
    let error = damage(&zip(&files));
    assert!(error.contains("more than"), "{error}");
}

/// Reads the file in `package` when no more than 100 bytes are allowed.
fn read_a_little(package: &[u8]) -> Result<Vec<u8>, String> {
    let archive = ZipArchive::new(Cursor::new(package.into()));
    read(&mut archive.unwrap(), "file", 100)
}

#[test]
fn a_file_is_too_large_when_its_header_or_its_content_is() {
    let small = zip(&[("file", &[b'x'; 100])]);
    assert_eq!(read_a_little(&small).unwrap(), [b'x'; 100]);
    let says_large = with_header(&small, 0, 22, 24, &101_u32.to_le_bytes());
    let error = read_a_little(&says_large).unwrap_err();
    assert!(error.contains("larger than 100"), "{error}");

    let large = zip(&[("file", &[b'x'; 5000])]);
    let says_small = with_header(&large, 0, 22, 24, &100_u32.to_le_bytes());
    let error = read_a_little(&says_small).unwrap_err();
    assert!(error.contains("larger than its declared"), "{error}");
}

#[test]
fn refuses_a_size_that_differs_between_the_headers() {
    let bytes = package(&metadata());
    let huge = 0xffff_fff0_u32.to_le_bytes();
    for (signature, offset) in [(LOCAL, 22), (CENTRAL, 24)] {
        let mut bytes = bytes.clone();
        let start = positions(&bytes, signature)[1] + offset;
        bytes[start..start + 4].copy_from_slice(&huge);
        let error = damage(&bytes);
        assert!(error.contains("header inconsistency"), "{error}");
    }
    let error = damage(&with_header(&bytes, 1, 22, 24, &huge));
    assert!(error.contains("larger than 536870912"), "{error}");
}

#[test]
fn a_damaged_package_is_never_a_panic() {
    let folder = TestFolder::new();
    let cache = folder.0.join("cache");
    let good = package(&metadata());
    let try_open = |bytes: &[u8]| unpack(&folder.write("hello.bext", bytes), &cache);
    assert_eq!(try_open(&good), Ok(()));
    for length in 0..good.len() {
        assert!(try_open(&good[..length]).is_err());
    }
    for index in 0..good.len() {
        for value in [0, 0xff, good[index] ^ 1] {
            let mut bytes = good.clone();
            bytes[index] = value;
            let _ = fs::remove_dir_all(&cache);
            let _ = try_open(&bytes);
        }
    }
}

#[test]
fn refuses_metadata_that_does_not_describe_the_libraries() {
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 5] = [
        (
            |metadata| build(metadata)["library"] = "../libhello.so".into(),
            "no library",
        ),
        (
            |metadata| build(metadata)["library"] = "libraries/other.so".into(),
            "no library",
        ),
        (
            |metadata| build(metadata)["checksum"] = "../../evil".into(),
            "not a checksum",
        ),
        (
            |metadata| build(metadata)["checksum"] = "A".repeat(64).into(),
            "not a checksum",
        ),
        (
            |metadata| build(metadata)["build"]["target"] = "other".into(),
            "for another platform",
        ),
    ];
    for (change, reason) in changes {
        let error = damage(&package(&changed(change)));
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn refuses_a_package_in_another_format() {
    let bytes = zip(&[(ExtensionInfo::FILE, b"{\"format\": 2, \"new\": true}")]);
    let error = refused(&bytes);
    assert!(matches!(
        error,
        ExtensionError::OtherFormat { format: 2, .. }
    ));
}

#[test]
fn refuses_a_library_with_another_checksum() {
    let metadata = changed(|metadata| build(metadata)["checksum"] = "0".repeat(64).into());
    let error = refused(&package(&metadata));
    assert!(matches!(error, ExtensionError::OtherLibrary { .. }));
}

#[test]
fn names_the_platforms_of_an_extension_for_others() {
    let metadata = changed(|metadata| {
        let mut other = build(metadata).take();
        other["build"]["target"] = "other-platform".into();
        metadata["builds"] = json!({"other-platform": other});
    });
    let message = refused(&package(&metadata)).to_string();
    assert!(message.contains("It is for: other-platform"), "{message}");
}

#[test]
fn names_each_part_of_the_build_that_differs() {
    let changes: [(&str, &str, &str); 11] = [
        ("/bevy_version", "9.0.0", "Bevy version"),
        ("/bevy_commit", "0123", "Bevy commit"),
        ("/bevy_changes", "4567", "Uncommitted changes in Bevy"),
        ("/rustc", "rustc 9", "Compiler"),
        ("/rustflags", "-Ctarget-cpu=native", "Compiler flags"),
        ("/profile/opt_level", "9", "Optimization level"),
        ("/profile/debug_info", "9", "Debug info"),
        ("/profile/debug_assertions", "maybe", "Debug assertions"),
        ("/target", "other-platform", "Platform"),
        ("/target_features", "avx512f", "Processor features"),
        ("/profile/panic", "none", "Panic setting"),
    ];
    for (field, value, what) in changes {
        let mut extension = serde_json::to_value(editor()).unwrap();
        *extension.pointer_mut(field).unwrap() = value.into();
        let differences = editor().differences(&serde_json::from_value(extension).unwrap());
        assert_eq!(differences.len(), 1);
        assert_eq!(differences[0].what, what);
        let message = differences[0].to_string();
        assert!(message.contains(value), "{message}");
    }
}

#[test]
#[cfg(all(feature = "shared", target_arch = "x86_64"))]
fn the_build_names_the_features_of_the_processor() {
    let features = editor().target_features;
    assert!(features.split(',').any(|name| name == "sse2"), "{features}");
}

#[test]
fn names_the_features_that_differ() {
    let metadata = changed(|metadata| {
        build(metadata)["build"]["bevy_features"] = json!(["bevy_ui", "webp"]);
    });
    let message = refused(&package(&metadata)).to_string();
    let expected = "Bevy features: also png in the editor, also webp in the extension";
    assert!(message.contains(expected), "{message}");
}

#[test]
fn refuses_everything_when_the_shared_library_is_of_another_editor() {
    let editor = Build {
        bevy_changes: "other".to_owned(),
        ..editor()
    };
    let error = refused_by(&package(&metadata()), Some(editor)).error;
    assert!(matches!(error, ExtensionError::OtherSharedBevy(_)));
}

#[test]
#[cfg(feature = "shared")]
fn a_library_the_system_cannot_open_is_refused() {
    let error = refused(&package(&metadata()));
    assert!(matches!(error, ExtensionError::Open(_)));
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

const MANIFEST: &str = "[package]\nname = \"bevy\"\n";

fn bevy() -> (TestFolder, PathBuf) {
    let folder = TestFolder::new();
    folder.write("Cargo.toml", MANIFEST);
    folder.write("src/lib.rs", "");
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
        ("src/lib.rs", "pub"),
        (
            "Cargo.toml",
            "[package]\nname = \"bevy\"\nversion = \"1.0.0\"\n",
        ),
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
    folder.write("src/lib.rs", "");
    folder.write("Cargo.toml", MANIFEST);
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
fn a_build_without_a_commit_and_a_hash_has_no_source() {
    let build = |commit: &str, changes: &str| Build {
        bevy_commit: commit.to_owned(),
        bevy_changes: changes.to_owned(),
        ..editor()
    };
    assert!(build("0a1b", "").has_source());
    assert!(build("", "4567").has_source());
    assert!(!build("", "").has_source());
}

#[test]
#[cfg(feature = "shared")]
fn refuses_everything_when_the_source_of_bevy_is_not_known() {
    let editor = Build {
        bevy_commit: String::new(),
        bevy_changes: String::new(),
        ..editor()
    };
    let error = refused_by(&package(&metadata()), Some(editor)).error;
    assert_eq!(error, ExtensionError::UnknownBevy);
}

#[test]
fn nothing_is_known_about_other_source() {
    let folder = TestFolder::new();
    let unknown = source::Source::default();
    assert_eq!(source::read(&folder.0), unknown);
    for state in ["\"dirty\": true", "\"dirty\":true"] {
        let info = format!("{{\"git\": {{\"sha1\": \"0a1b\", {state}}}}}");
        folder.write(".cargo_vcs_info.json", info);
        assert_eq!(source::read(&folder.0), unknown);
    }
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
