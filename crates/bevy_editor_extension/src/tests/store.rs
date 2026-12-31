use alloc::sync::Arc;
use std::sync::{Mutex, PoisonError};

use bevy_app::{AppExit, Plugin};

use super::*;
use crate::{
    folder::is_own_file,
    load::load_all,
    start::{Note, Suspects, FRAMES},
    ExtensionFile, ExtensionId, ExtensionObstacle, ExtensionStart, ExtensionStore, InstallError,
    ListedExtension,
};

const NAME: &str = "hello";

fn read_notes(starts: &Path) -> Vec<Note> {
    let notes = fs::read_dir(starts).into_iter().flatten().flatten();
    let texts = notes.map(|note| fs::read_to_string(note.path()).unwrap());
    let texts = texts.filter(|text| !text.is_empty());
    texts
        .map(|text| serde_json::from_str(&text).unwrap())
        .collect()
}

/// A store in a folder that is removed when the test ends.
struct TestStore {
    folder: TestFolder,
    store: ExtensionStore,
}

impl TestStore {
    fn new() -> Self {
        let folder = TestFolder::new();
        let store = ExtensionStore::new(folder.0.join("data"), folder.0.join("settings"));
        Self { folder, store }
    }

    fn package(&self, name: &str, version: &str) -> PathBuf {
        let metadata = changed(|metadata| {
            metadata["name"] = name.into();
            metadata["version"] = version.into();
        });
        let file = format!("{name}-{version}.bext");
        self.folder.write(&file, package(&metadata))
    }

    fn install(&self, version: &str) -> ExtensionId {
        let file = self.package(NAME, version);
        self.store.install(&file, true).unwrap().id
    }

    /// Installs a trusted extension.
    fn trusted(&self) -> ExtensionId {
        let id = self.install("1.0.0");
        self.store.answer(&id, true).unwrap();
        id
    }

    fn list(&self, used: &[&str]) -> Vec<ListedExtension> {
        let used: Vec<_> = used
            .iter()
            .map(|name| (name.to_string(), "1.0.0".to_owned()))
            .collect();
        self.store.list(&used, Some(&editor())).unwrap()
    }

    /// The first extension in the list when a project uses it.
    fn used(&self) -> ListedExtension {
        self.list(&[NAME]).swap_remove(0)
    }

    /// Starts editors until the extension is blamed. A program that another test starts can hold the lock
    /// of a note for a moment.
    fn start_until_blamed(&self) {
        for _ in 0..100 {
            drop(self.store.start().unwrap());
            if self.used().obstacle == Some(ExtensionObstacle::EndedEditor) {
                assert_eq!(self.store.untold().len(), 1);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the extension is not blamed");
    }

    fn notes(&self) -> Vec<Note> {
        read_notes(&self.store.packages().join("starts"))
    }
}

#[test]
fn a_project_cannot_load_what_is_not_installed_and_trusted() {
    let test = TestStore::new();
    let missing = test.used();
    assert_eq!(missing.obstacle, Some(ExtensionObstacle::NotInstalled));
    assert_eq!(missing.to_load(), None);
    assert!(!test.store.packages().exists());

    let id = test.install("1.0.0");
    let unknown = test.used();
    assert_eq!(unknown.obstacle, Some(ExtensionObstacle::NotAsked));
    assert_eq!(unknown.to_load(), None);

    test.store.answer(&id, false).unwrap();
    let refused = test.used();
    assert_eq!(refused.obstacle, Some(ExtensionObstacle::NotTrusted));
    assert_eq!(refused.to_load(), None);

    test.store.answer(&id, true).unwrap();
    let trusted = test.used();
    assert_eq!(trusted.obstacle, None);
    assert_eq!(trusted.used.as_deref(), Some("1.0.0"));
    let to_load = trusted.to_load().unwrap();
    assert_eq!(to_load.checksum, Some(id.checksum));
    assert_eq!(test.list(&[])[0].to_load(), None);
}

#[test]
fn a_changed_package_is_not_trusted() {
    let test = TestStore::new();
    test.trusted();
    let to_load = test.used().to_load().unwrap();
    let changed = changed(|metadata| {
        metadata["version"] = "1.0.0".into();
        metadata["description"] = "Something else".into();
    });
    fs::write(&to_load.file, package(&changed)).unwrap();
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::NotAsked));

    let mut app = App::new();
    let file = to_load.file.clone();
    let cache = test.folder.0.join("cache");
    load_file(&mut app, to_load, &cache);
    let refused = &app.world().resource::<EditorExtensions>().refused[0];
    assert_eq!(refused.error, ExtensionError::Changed { file });
    assert!(!cache.exists());
}

#[expect(
    unsafe_code,
    reason = "The function that loads extensions trusts them."
)]
fn load_file(app: &mut App, file: ExtensionFile, cache: &Path) {
    // SAFETY: The library has no code.
    unsafe {
        app.load_editor_extensions([file], Some(cache), Some(editor()));
    }
}

#[test]
fn another_package_is_only_replaced_when_that_is_wanted() {
    let test = TestStore::new();
    let old = test.trusted();
    let newer = test.package(NAME, "1.1.0");
    let error = test.store.install(&newer, false).unwrap_err();
    let in_use = InstallError::InUse {
        name: NAME.into(),
        installed: "1.0.0".into(),
        version: "1.1.0".into(),
    };
    assert_eq!(error, in_use);
    assert_eq!(test.used().installed.unwrap().id, old);

    let same = test.package(NAME, "1.0.0");
    test.store.install(&same, false).unwrap();
    assert_eq!(test.used().obstacle, None);

    test.store.install(&newer, true).unwrap();
    let list = test.list(&[NAME]);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].installed.as_ref().unwrap().id.version, "1.1.0");
    assert_eq!(list[0].obstacle, Some(ExtensionObstacle::NotAsked));

    test.store.install(&same, true).unwrap();
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::NotAsked));
    assert!(!test.used().is_trusted);
}

#[test]
fn another_package_than_the_trusted_one_is_told() {
    let test = TestStore::new();
    let trusted = |test: &TestStore| {
        let used = test.used();
        (used.is_trusted, used.trusted_before)
    };
    let old = test.install("1.0.0");
    assert_eq!(trusted(&test), (false, None));
    test.store.answer(&old, true).unwrap();
    assert_eq!(trusted(&test), (true, None));

    let place = test.store.packages().join("hello.bext");
    let original = fs::read(&place).unwrap();
    fs::copy(test.package(NAME, "1.1.0"), &place).unwrap();
    assert_eq!(trusted(&test), (false, Some("1.0.0".into())));
    fs::write(&place, original).unwrap();
    assert_eq!(trusted(&test), (true, None));

    let newer = test.install("1.1.0");
    assert_eq!(trusted(&test), (false, Some("1.0.0".into())));
    test.store.answer(&newer, false).unwrap();
    assert_eq!(trusted(&test), (false, None));
    test.install("1.2.0");
    assert_eq!(trusted(&test), (false, None));

    let newest = test.trusted();
    fs::copy(test.package(NAME, "1.3.0"), &place).unwrap();
    test.store.remove(NAME).unwrap();
    test.install(&newest.version);
    assert_eq!(trusted(&test), (false, None));
}

#[test]
fn names_that_differ_in_case_are_one_extension() {
    let test = TestStore::new();
    test.install("1.0.0");
    let other = test.package("Hello", "1.0.0");
    let error = test.store.install(&other, false).unwrap_err();
    assert!(matches!(error, InstallError::InUse { .. }), "{error}");
    test.store.install(&other, true).unwrap();
    let list = test.list(&[]);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Hello");
}

#[test]
fn a_package_needs_a_name_and_a_version_that_are_harmless() {
    let test = TestStore::new();
    let long = "a".repeat(65);
    for name in [
        "",
        "../hello",
        "a/b",
        ".hidden",
        "-x",
        "1st",
        "con",
        "Com1",
        "a b",
        "\u{202e}a",
        &long,
    ] {
        let metadata = changed(|metadata| metadata["name"] = name.into());
        let file = test.folder.write("a.bext", package(&metadata));
        let error = test.store.install(&file, true).unwrap_err().to_string();
        assert!(error.contains("is not the name of a package"), "{error}");
    }
    for version in ["", "1.0\n2", "1 0", &"1".repeat(65)] {
        let metadata = changed(|metadata| metadata["version"] = version.into());
        let file = test.folder.write("a.bext", package(&metadata));
        let error = test.store.install(&file, true).unwrap_err().to_string();
        assert!(error.contains("is not a version"), "{error}");
    }
    assert!(test.list(&[]).is_empty());
    let outside = test.folder.write("outside.bext", "");
    fs::create_dir_all(test.store.packages()).unwrap();
    assert!(test.store.remove("../outside").is_err());
    assert!(outside.exists());
    for name in ["hello-tools", "_a", "comet1"] {
        let file = test.package(name, "1.0.0");
        test.store.install(&file, false).unwrap();
    }
}

#[test]
fn a_package_that_is_damaged_or_under_another_name_is_listed() {
    let test = TestStore::new();
    test.install("1.0.0");
    let folder = test.store.packages();
    fs::rename(folder.join("hello.bext"), folder.join("other.bext")).unwrap();
    fs::write(folder.join("broken.bext"), "no package").unwrap();
    let list = test.list(&[]);
    let names: Vec<_> = list.iter().map(|listed| &*listed.name).collect();
    assert_eq!(names, ["broken", "other"]);
    for listed in &list {
        let damaged = matches!(
            listed.obstacle,
            Some(ExtensionObstacle::Unfit(ExtensionError::Damaged { .. }))
        );
        assert!(damaged && listed.installed.is_none(), "{listed:?}");
    }
    test.store.remove("broken").unwrap();
    assert_eq!(test.list(&[]).len(), 1);
}

#[test]
fn removing_a_package_forgets_that_it_was_trusted() {
    let test = TestStore::new();
    test.trusted();
    test.store.remove(NAME).unwrap();
    assert!(test.list(&[]).is_empty());
    test.install("1.0.0");
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::NotAsked));
}

#[test]
fn a_package_for_another_editor_says_why() {
    let test = TestStore::new();
    test.trusted();
    let unfit = |build: Option<&Build>| {
        let used = [(NAME.to_owned(), String::new())];
        let listed = test.store.list(&used, build).unwrap().swap_remove(0);
        assert_eq!(listed.to_load(), None);
        listed.obstacle.unwrap()
    };
    let no_shared = ExtensionObstacle::Unfit(ExtensionError::NoSharedBevy);
    assert_eq!(unfit(None), no_shared);
    let other = Build {
        rustc: "another".into(),
        ..editor()
    };
    let error = unfit(Some(&other));
    let is_other = matches!(
        error,
        ExtensionObstacle::Unfit(ExtensionError::OtherBuild(_))
    );
    assert!(is_other, "{error:?}");
}

#[test]
fn damaged_answers_trust_nothing_and_are_kept() {
    let test = TestStore::new();
    let id = test.trusted();
    let answers = test.folder.0.join("settings/trusted.json");
    let text = fs::read_to_string(&answers).unwrap();
    let damaged = &text[..text.len() / 2];
    for damaged in [damaged, "[]", "{\"extensions\": 1}", "\u{0}"] {
        fs::write(&answers, damaged).unwrap();
        assert_eq!(test.used().obstacle, Some(ExtensionObstacle::NotAsked));
        test.store.answer(&id, true).unwrap();
        assert_eq!(test.used().obstacle, None);
        let kept = fs::read_to_string(answers.with_extension("json.damaged")).unwrap();
        assert_eq!(kept, damaged);
    }
}

#[test]
#[cfg(unix)]
fn only_the_user_can_change_packages_and_answers() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let test = TestStore::new();
    test.trusted();
    let settings = test.folder.0.join("settings");
    for folder in [test.store.packages(), &settings] {
        let mode = fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert!(is_own_file(&settings.join("trusted.json"), &settings).unwrap());

    let moved = test.folder.0.join("moved");
    fs::rename(&settings, &moved).unwrap();
    symlink(&moved, &settings).unwrap();
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::NotAsked));
    fs::remove_file(&settings).unwrap();
    fs::rename(&moved, &settings).unwrap();
    assert_eq!(test.used().obstacle, None);

    let packages = test.store.packages();
    fs::rename(packages, &moved).unwrap();
    symlink(&moved, packages).unwrap();
    assert!(test.store.list(&[], Some(&editor())).is_err());
}

#[test]
fn nothing_changes_while_another_program_has_locked_the_folder() {
    let test = TestStore::new();
    let id = test.install("1.0.0");
    let newer = test.package(NAME, "1.1.0");
    let _lock = test.store.lock().unwrap();
    std::thread::scope(|scope| {
        let store = &test.store;
        let changes = [
            scope.spawn(|| store.start().unwrap_err().to_string()),
            scope.spawn(|| store.install(&newer, true).unwrap_err().to_string()),
            scope.spawn(|| store.remove(NAME).unwrap_err().to_string()),
            scope.spawn(|| store.answer(&id, true).unwrap_err().to_string()),
            scope.spawn(|| store.try_again(&id.checksum).unwrap_err().to_string()),
        ];
        for change in changes {
            let error = change.join().unwrap();
            assert!(error.contains("locked the folder for too long"), "{error}");
        }
    });
    let installed = test.used().installed.unwrap();
    assert_eq!(installed.id, id);
}

#[test]
fn an_extension_that_ends_the_editor_is_left_off_until_it_is_tried_again() {
    let test = TestStore::new();
    let id = test.trusted();
    let mut start = test.store.start().unwrap();
    assert_eq!(test.used().obstacle, None);
    start.suspect(core::slice::from_ref(&id)).unwrap();
    drop(start);

    test.start_until_blamed();
    assert_eq!(test.used().to_load(), None);
    drop(test.store.start().unwrap());
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::EndedEditor));

    test.store.try_again(&id.checksum).unwrap();
    assert!(test.used().to_load().is_some());
    for _ in 0..3 {
        drop(test.store.start().unwrap());
        assert_eq!(test.used().obstacle, None);
    }
}

/// Starts editors until the notes that are left over were read.
fn start_until_read(test: &TestStore) {
    let is_read = || {
        drop(test.store.start().unwrap());
        test.notes().iter().all(|note| note.suspects.is_empty())
    };
    let mut tries = 0..100;
    while !is_read() {
        tries.next().unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_end_after_the_first_frames_blames_when_it_happens_twice_in_a_row() {
    let test = TestStore::new();
    let id = test.trusted();
    let end_by_force = || {
        let mut start = test.store.start().unwrap();
        start.suspect(core::slice::from_ref(&id)).unwrap();
        start.run().unwrap();
        drop(start);
        start_until_read(&test);
    };
    end_by_force();
    assert_eq!(test.used().obstacle, None);
    assert!(test.store.untold().is_empty());

    let mut start = test.store.start().unwrap();
    start.suspect(core::slice::from_ref(&id)).unwrap();
    start.finish();
    end_by_force();
    assert_eq!(test.used().obstacle, None);
    end_by_force();
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::EndedEditor));
}

#[test]
fn an_extension_that_is_off_is_told_until_the_user_has_seen_it() {
    let test = TestStore::new();
    let id = test.trusted();
    let mut start = test.store.start().unwrap();
    start.suspect(core::slice::from_ref(&id)).unwrap();
    drop(start);
    test.start_until_blamed();
    drop(test.store.start().unwrap());
    assert_eq!(test.store.untold(), core::slice::from_ref(&id));
    test.store.set_told(&[id]).unwrap();
    assert!(test.store.untold().is_empty());
    assert_eq!(test.used().obstacle, Some(ExtensionObstacle::EndedEditor));
}

#[test]
fn another_editor_that_is_starting_blames_nobody() {
    let test = TestStore::new();
    let id = test.trusted();
    let mut first = test.store.start().unwrap();
    first.suspect(core::slice::from_ref(&id)).unwrap();
    let second = test.store.start().unwrap();
    assert_eq!(test.used().obstacle, None);
    drop(second);
    drop(test.store.start().unwrap());
    assert_eq!(test.used().obstacle, None);
    drop(first);
    test.start_until_blamed();
}

#[test]
fn a_new_version_is_not_blamed_for_the_old_one() {
    let test = TestStore::new();
    let id = test.trusted();
    test.store.start().unwrap().suspect(&[id]).unwrap();
    test.start_until_blamed();
    let newer = test.install("1.1.0");
    test.store.answer(&newer, true).unwrap();
    assert_eq!(test.used().obstacle, None);
}

#[test]
fn a_damaged_note_blames_nobody() {
    let test = TestStore::new();
    let id = test.trusted();
    test.store.start().unwrap().suspect(&[id]).unwrap();
    let starts = test.store.packages().join("starts");
    let note = fs::read_dir(&starts).unwrap().next().unwrap().unwrap();
    fs::write(note.path(), "[{\"checksum\"").unwrap();
    drop(test.store.start().unwrap());
    assert_eq!(test.used().obstacle, None);
}

#[test]
fn a_shorter_note_replaces_a_longer_one() {
    let test = TestStore::new();
    let id = test.trusted();
    let mut start = test.store.start().unwrap();
    start.suspect(&[id.clone(), id.clone()]).unwrap();
    start.suspect(&[]).unwrap();
    assert_eq!(test.notes(), [Note::default()]);
}

/// Keeps the text of the note when it is finished and cleaned up.
struct ReadNote(Arc<Mutex<Vec<Note>>>, PathBuf);

impl ReadNote {
    fn read(&self) {
        let mut found = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        found.extend(read_notes(&self.1));
    }
}

impl Plugin for ReadNote {
    fn build(&self, _: &mut App) {}

    fn finish(&self, _: &mut App) {
        self.read();
    }

    fn cleanup(&self, _: &mut App) {
        self.read();
    }

    fn is_unique(&self) -> bool {
        false
    }
}

#[test]
fn the_extension_whose_plugin_is_finished_is_noted() {
    let test = TestStore::new();
    let id = |name: &str| ExtensionId {
        checksum: name.into(),
        name: name.into(),
        version: "1.0.0".into(),
    };
    let read = Arc::new(Mutex::new(Vec::new()));
    let starts = test.store.packages().join("starts");
    let mut app = App::new();
    app.insert_resource(test.store.start().unwrap());
    for name in ["one", "two"] {
        let note = ReadNote(read.clone(), starts.clone());
        app.add_plugins(Suspects([id(name)].into()))
            .add_plugins(note);
    }
    app.finish();
    app.cleanup();
    let read = read.lock().unwrap();
    let noted: Vec<_> = read.iter().map(|note| note.suspects.clone()).collect();
    let expected = ["one", "two", "one", "two"].map(|name| vec![id(name)]);
    assert_eq!(noted, expected);
}

/// Loads two extensions, of which the last can be one without a checksum, and returns who is noted while
/// they load, afterwards, and in the `finish` of their plugins and at its end.
fn noted_while_loading(is_last_named: bool) -> Vec<Vec<String>> {
    let test = TestStore::new();
    let starts = test.store.packages().join("starts");
    let mut files: Vec<_> = ["one", "two"]
        .into_iter()
        .map(|name| {
            let file = test.package(name, "1.0.0");
            let id = test.store.install(&file, false).unwrap().id;
            test.store.answer(&id, true).unwrap();
            let used = [(name.to_owned(), "1.0.0".to_owned())];
            let listed = test.store.list(&used, Some(&editor())).unwrap();
            listed[0].to_load().unwrap()
        })
        .collect();
    if is_last_named {
        files[1].checksum = None;
    }
    let read = Arc::new(Mutex::new(Vec::new()));
    let note = || ReadNote(read.clone(), starts.clone());
    let mut app = App::new();
    app.insert_resource(test.store.start().unwrap());
    load_all(&mut app, files, |app, package| {
        note().read();
        app.add_plugins(note());
        package.map(|package| package.info)
    });
    note().read();
    app.add_plugins(note());
    app.finish();
    let read = read.lock().unwrap();
    let names = |note: &Note| note.suspects.iter().map(|id| id.name.clone()).collect();
    read.iter().map(names).collect()
}

#[test]
fn each_extension_is_noted_while_it_loads_and_all_of_them_afterwards() {
    let expected: [&[&str]; 6] = [
        &["one"],
        &["two"],
        &["one", "two"],
        &["one"],
        &["two"],
        &["one", "two"],
    ];
    assert_eq!(noted_while_loading(false), expected);
}

#[test]
fn nobody_is_blamed_beside_an_extension_without_a_checksum() {
    let expected: [&[&str]; 6] = [&["one"], &[], &[], &["one"], &[], &[]];
    assert_eq!(noted_while_loading(true), expected);
}

fn app_that_starts(test: &TestStore) -> App {
    let mut app = App::new();
    app.add_message::<AppExit>();
    app.insert_resource(test.store.start().unwrap());
    let file = test.used().to_load().unwrap();
    load_file(&mut app, file, &test.folder.0.join("cache"));
    app
}

#[test]
fn the_note_is_removed_when_the_editor_has_run_for_some_time() {
    let test = TestStore::new();
    test.trusted();
    let mut app = app_that_starts(&test);
    let is_running = |test: &TestStore| test.notes()[0].runs;
    for _ in 1..FRAMES {
        app.update();
    }
    assert!(!is_running(&test));
    app.update();
    assert!(is_running(&test));
    for _ in 0..FRAMES {
        app.update();
    }
    assert!(is_running(&test));
    let mut start = app.world_mut().resource_mut::<ExtensionStart>();
    assert!(start.watched >= Duration::from_secs(5));
    start.watched = Duration::ZERO;
    app.update();
    assert!(test.notes().is_empty());
    assert!(!app.world().contains_resource::<ExtensionStart>());
}

#[test]
fn the_note_is_removed_when_the_editor_ends_by_itself() {
    let test = TestStore::new();
    test.trusted();
    let mut app = app_that_starts(&test);
    app.world_mut().write_message(AppExit::Success);
    app.update();
    assert!(test.notes().is_empty());
}

#[test]
fn nothing_is_opened_when_the_note_cannot_be_written() {
    let test = TestStore::new();
    test.trusted();
    let mut app = App::new();
    app.insert_resource(ExtensionStart::read_only(
        &test.store,
        &test.folder.write("note", ""),
    ));
    let cache = test.folder.0.join("cache");
    load_file(&mut app, test.used().to_load().unwrap(), &cache);
    let refused = &app.world().resource::<EditorExtensions>().refused[0];
    assert!(
        matches!(refused.error, ExtensionError::NoNote(_)),
        "{:?}",
        refused.error
    );
    assert!(!cache.exists());
}
