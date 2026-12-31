//! Packs an extension with a small stand-in for Bevy and a script in place of an editor.
#![cfg(unix)]

use std::{
    env,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{self, Command, Output, Stdio},
    thread,
    time::Duration,
};

use serde_json::{json, Value};

const BEVY: &str = r#"
#[macro_export]
macro_rules! editor_extension {
    () => {
        const RECORD: &[u8] = concat!(
            "\0bevy_editor_extension\x03{\"name\":\"", env!("CARGO_PKG_NAME"),
            "\",\"version\":\"", env!("CARGO_PKG_VERSION"), "\",\"build\":", $crate::build!(),
            ",\"crates\":", env!("BEVY_EXTENSION_CRATES"), "}\0"
        ).as_bytes();
        #[unsafe(no_mangle)]
        pub static BEVY_EDITOR_EXTENSION_RECORD: [u8; RECORD.len()] = *RECORD.as_array().unwrap();
    };
}
include!(concat!(env!("OUT_DIR"), "/build.rs"));
"#;

/// Records the variables that change how Cargo builds.
const BEVY_BUILD: &str = r##"
use std::{env, fs, process::Command};

fn main() {
    let output = Command::new(env::var("RUSTC").unwrap()).arg("-vV").output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    let line = |start| text.lines().find(|line| line.starts_with(start)).unwrap();
    let names = ["RUSTFLAGS", "CARGO_INCREMENTAL", "CARGO_BUILD_RUSTFLAGS", "CARGO_BUILD_INCREMENTAL"];
    let variables: Vec<_> = env::vars()
        .filter(|(name, _)| name.starts_with("CARGO_PROFILE_") || names.contains(&&**name))
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let build = format!(
        r#"{{"rustc":"{}, {}","target":"{}","variables":"{}"}}"#,
        line("rustc "), line("LLVM"), env::var("TARGET").unwrap(), variables.join(" "),
    );
    let file = env::var("OUT_DIR").unwrap() + "/build.rs";
    let text = format!("#[macro_export]\nmacro_rules! build {{ () => {{ {build:?} }} }}\n");
    fs::write(file, text).unwrap();
}
"##;

/// Changes a file of its own package if there is a file `changes`.
const COMMON_BUILD: &str = r#"
fn main() {
    if std::path::Path::new("changes").exists() {
        std::fs::write("other", "text").unwrap();
    }
}
"#;

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Folder {
    /// Writes a Bevy, an extension that also uses the crate `common`, and an editor.
    fn new(name: &str) -> Self {
        let folder = env::temp_dir().join(format!("bevy_cli_pack_{name}_{}", process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let folder = Self(folder.canonicalize().unwrap());

        let package = |name: &str, rest: &str| {
            let text = format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}\n[workspace]\n"
            );
            folder.write(&format!("{name}/Cargo.toml"), &text);
        };
        package("bevy", "");
        folder.write("bevy/src/lib.rs", BEVY);
        folder.write("bevy/build.rs", BEVY_BUILD);
        package("common", "");
        folder.write("common/src/lib.rs", "");
        folder.write("common/build.rs", COMMON_BUILD);
        package(
            "hello",
            "[lib]\ncrate-type = [\"cdylib\"]\n[dependencies]\nbevy = { path = \"../bevy\" }\n\
            common = { path = \"../common\" }",
        );
        folder.write("hello/src/lib.rs", "bevy::editor_extension!();");
        package("editor", "[dependencies]\nbevy = { path = \"../bevy\" }");
        folder.write("editor/src/main.rs", "fn main() {}");

        folder.write_info(|_| {});
        folder.write_editor("exit 0");
        folder
    }

    fn write(&self, file: &str, text: &str) {
        let file = self.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.0.join(file)).unwrap()
    }

    /// Writes the script that answers as the editor. `check` is what it does with an extension.
    fn write_editor(&self, check: &str) {
        let info = self.0.join("info.json");
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = --build-info ]; then exec cat '{}'; fi\n{check}\n",
            info.display()
        );
        self.write("editor.sh", &text);
        let file = self.0.join("editor.sh");
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Writes what the editor tells about its build, after `change`.
    fn write_info(&self, change: impl FnOnce(&mut Value)) {
        let run = |program: &str, arguments: &[&str]| {
            let mut command = Command::new(program);
            command.current_dir(self.0.join("editor")).args(arguments);
            let output = command.env("CARGO_HOME", self.0.join("home")).output();
            String::from_utf8(output.unwrap().stdout).unwrap()
        };
        let arguments = "tree --offline --edges no-dev --prefix depth --format {p}\t{f}";
        let crates = run("cargo", &arguments.split(' ').collect::<Vec<_>>());
        let compiler = run("rustc", &["-vV"]);
        let line = |start| {
            let mut lines = compiler.lines();
            lines.find_map(|line| line.starts_with(start).then_some(line))
        };
        let version = format!("{}, {}", line("rustc ").unwrap(), line("LLVM").unwrap());
        let mut info = json!({
            "format": 2,
            "bevy": self.0.join("bevy"),
            "build": {
                "rustc": version,
                "target": line("host: ").unwrap()["host: ".len()..],
                "variables": "CARGO_INCREMENTAL=0",
            },
            "profile": "dev",
            "platform": "",
            "environment": { "CARGO_INCREMENTAL": "0" },
            "configuration": [],
            "crates": crates,
            "states": [],
            "manifest": self.read("editor/Cargo.toml"),
            "lock_file": self.read("editor/Cargo.lock"),
        });
        change(&mut info);
        self.write("info.json", &info.to_string());
    }

    /// `bevy extension pack` with settings in variables that the editor was built without.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bevy"));
        command.args(["extension", "pack", "--editor"]);
        command.arg(self.0.join("editor.sh"));
        command.arg(self.0.join("hello"));
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("CARGO_") {
                command.env_remove(name);
            }
        }
        command.env("CARGO_HOME", self.0.join("home"));
        command.env("CARGO_NET_OFFLINE", "true");
        command.env("RUSTFLAGS", "--cfg other");
        command.env("CARGO_BUILD_INCREMENTAL", "true");
        command.env("CARGO_PROFILE_DEV_CODEGEN_UNITS", "3");
        command
    }

    fn pack(&self) -> Output {
        self.command().output().unwrap()
    }

    /// Packs and returns why that failed. No package is left.
    fn refused(&self) -> String {
        let output = self.pack();
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success(), "{error}");
        if let Ok(files) = fs::read_dir(self.0.join("hello/target")) {
            let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
            let names: Vec<_> = names.filter(|name| name.contains(".bext")).collect();
            assert!(names.is_empty(), "{names:?}");
        }
        error
    }
}

/// The part about the library in the metadata of a package.
fn library(package: &Path) -> Value {
    let mut package = zip::ZipArchive::new(File::open(package).unwrap()).unwrap();
    let mut text = String::new();
    let mut file = package.by_name("extension.json").unwrap();
    file.read_to_string(&mut text).unwrap();
    let metadata: Value = serde_json::from_str(&text).unwrap();
    let mut libraries = metadata["builds"].as_object().unwrap().values().cloned();
    libraries.next().unwrap()
}

#[test]
fn packs_with_the_variables_of_the_editor_and_names_the_crates() {
    let folder = Folder::new("whole");
    let output = folder.pack();
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{error}");
    let package = folder.0.join("hello/target/hello-0.1.0.bext");
    let answer = String::from_utf8(output.stdout).unwrap();
    assert_eq!(Path::new(answer.trim()), package);

    let library = library(&package);
    assert_eq!(library["build"]["variables"], "CARGO_INCREMENTAL=0");
    let crates = &library["crates"];
    assert_eq!(crates.as_array().unwrap().len(), 1, "{crates}");
    assert_eq!(crates[0]["name"], "common");

    let crates = crates.clone();
    fs::remove_file(package).unwrap();
    folder.write_info(|info| info["states"] = crates);
    folder.write("common/src/lib.rs", "pub struct Other;");
    let error = folder.refused();
    assert!(error.contains("other files of `common 0.1.0`"), "{error}");
}

#[test]
fn a_package_that_the_editor_refuses_is_not_kept() {
    let folder = Folder::new("refused");
    folder.write_editor("echo not this one >&2; exit 1");
    let error = folder.refused();
    assert!(error.contains("not this one"), "{error}");
}

#[test]
fn a_library_with_another_build_record_is_an_error() {
    let folder = Folder::new("record");
    folder.write_info(|info| info["build"]["feature"] = "png".into());
    let error = folder.refused();
    let expected = "feature: \"png\" in the editor, nothing in the extension";
    assert!(error.contains(expected), "{error}");
}

#[test]
fn a_configuration_with_a_setting_that_the_editor_lacks_is_an_error() {
    let folder = Folder::new("configuration");
    folder.write("hello/.cargo/config.toml", "[profile.dev]\nstrip = true\n");
    let error = folder.refused();
    assert!(error.contains("sets `profile.dev.strip`"), "{error}");
}

#[test]
fn a_dependency_that_changes_during_the_build_is_an_error() {
    let folder = Folder::new("changed");
    folder.write("common/changes", "");
    let error = folder.refused();
    assert!(error.contains("changed while hello was built"), "{error}");
}

#[test]
fn waits_while_another_one_packs_in_the_same_folder() {
    let folder = Folder::new("turn");
    let place = folder.0.join("hello/target/bevy-extension");
    fs::create_dir_all(&place).unwrap();
    let lock = File::create(place.join(".lock")).unwrap();
    lock.lock().unwrap();

    let mut command = folder.command();
    let mut packing = command
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut errors = BufReader::new(packing.stderr.take().unwrap());
    let mut line = String::new();
    errors.read_line(&mut line).unwrap();
    assert!(line.starts_with("Waiting for another"), "{line}");
    thread::sleep(Duration::from_millis(300));
    let is_waiting = !place.join("hello").exists();
    drop(lock);
    let mut rest = String::new();
    errors.read_to_string(&mut rest).unwrap();
    assert!(packing.wait().unwrap().success(), "{rest}");
    assert!(is_waiting);
}
