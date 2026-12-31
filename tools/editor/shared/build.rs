//! Lets the program find its shared libraries, and records what it is built from.

use std::{
    collections::BTreeSet,
    env,
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=Cargo.toml");
    println!("cargo::rerun-if-changed=Cargo.lock");
    println!("cargo::rerun-if-env-changed=CARGO_INCREMENTAL");
    let own_folder = match variable("CARGO_CFG_TARGET_VENDOR").as_str() {
        "apple" => "@executable_path",
        _ => "$ORIGIN",
    };
    for folder in [own_folder, &standard_library()] {
        println!("cargo::rustc-link-arg-bins=-Wl,-rpath,{folder}");
    }

    let output = PathBuf::from(variable("OUT_DIR"));
    let write = |file: &str, text: &str| {
        fs::write(output.join(file), text).expect("the output folder can be written");
    };
    let crates = crates();
    let own = |file| fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file));
    for text in [
        own("Cargo.toml").expect("the package has a manifest"),
        own("Cargo.lock").expect("the package has a lock file"),
        crates.clone(),
    ] {
        if let Some(server) = server_with_password(&text) {
            panic!(
                "a dependency from {server} has a user name or password in its URL, which everyone with this \
                program could read. Take it out of the URL and use a credential helper of Git"
            );
        }
    }
    write("crates", &crates);
    for manifest in manifests(&crates) {
        println!("cargo::rerun-if-changed={}", manifest.display());
    }
    write("environment", &environment());
    write("configuration", &configuration().join("\0"));
    println!("cargo::rustc-env=EDITOR_PROFILE={}", profile(&output));
    let platform = variable("TARGET");
    let is_given = is_in_folder_of(&output, &platform);
    println!(
        "cargo::rustc-env=EDITOR_PLATFORM={}",
        if is_given { &platform } else { "" }
    );
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

/// The folder of the Rust toolchain with its shared libraries.
fn standard_library() -> String {
    let mut command = Command::new(variable("RUSTC"));
    command.args(["--print", "target-libdir"]);
    command.args(["--target", &variable("TARGET")]);
    run(&mut command).trim().to_owned()
}

/// The crates of the program with their features.
fn crates() -> String {
    let mut command = Command::new(variable("CARGO"));
    command.args(["tree", "--locked", "--edges", "no-dev"]);
    command.args(["--prefix", "depth", "--format", "{p}\t{f}"]);
    if variable("TARGET") != variable("HOST") {
        command.args(["--target", &variable("TARGET")]);
    }
    run(&mut command)
}

/// The manifests of the crates that are in a folder, which Cargo writes as `name v1.0.0 (folder)`.
fn manifests(crates: &str) -> BTreeSet<PathBuf> {
    let folders = crates.lines().filter_map(|line| {
        let (package, _) = line.split_once('\t')?;
        let (_, folder) = package.strip_suffix(')')?.rsplit_once(" (")?;
        Some(Path::new(folder).join("Cargo.toml"))
    });
    folders.filter(|manifest| manifest.is_file()).collect()
}

fn run(command: &mut Command) -> String {
    let output = command.output().expect("the toolchain runs");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?} failed: {errors}");
    String::from_utf8(output.stdout).expect("the toolchain writes UTF-8")
}

/// Finds a URL that contains what someone signs in with, and returns the server in it. The user name in
/// an SSH URL is not a secret.
fn server_with_password(text: &str) -> Option<&str> {
    text.match_indices("://").find_map(|(index, separator)| {
        let is_word = |character: char| character.is_ascii_alphanumeric() || character == '+';
        let scheme = text[..index].rsplit(|character| !is_word(character)).next();
        let rest = &text[index + separator.len()..];
        let is_end = |character: char| "/?#\"'<> )\n\r\t".contains(character);
        let (user, server) = rest.split(is_end).next()?.rsplit_once('@')?;
        let is_ssh = scheme.is_some_and(|scheme| scheme.ends_with("ssh"));
        (!is_ssh || user.contains(':')).then_some(server)
    })
}

/// The variables that change how Cargo builds, one in each line.
fn environment() -> String {
    env::vars()
        .filter(|(name, _)| {
            ["CARGO_INCREMENTAL", "CARGO_ENCODED_RUSTFLAGS"].contains(&name.as_str())
                || name.starts_with("CARGO_PROFILE_")
        })
        .map(|(name, value)| format!("{name}={value}\n"))
        .collect()
}

/// The [`settings`] in the configuration files of Cargo, starting with the file for all projects.
fn configuration() -> Vec<String> {
    let home = env::var_os("CARGO_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(env::home_dir()?.join(".cargo")));
    let own = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors();
    let mut folders: Vec<_> = own.map(|folder| folder.join(".cargo")).collect();
    folders.retain(|folder| Some(folder) != home.as_ref());
    folders.extend(home);
    let files = folders
        .iter()
        .rev()
        .flat_map(|folder| ["config", "config.toml"].map(|name| folder.join(name)));
    let files = files.filter_map(|file| {
        let text = fs::read_to_string(&file).ok()?;
        println!("cargo::rerun-if-changed={}", file.display());
        Some(settings(&text))
    });
    files.filter(|text| !text.is_empty()).collect()
}

/// The lines of a configuration file that are about profiles or incremental builds. The other ones can
/// hold secrets.
fn settings(configuration: &str) -> String {
    let mut table = "";
    let lines = configuration.lines().filter(|line| {
        let line = line.trim_start();
        if line.starts_with('[') {
            table = line;
        }
        let is_build = table.starts_with("[build]");
        let is_incremental = is_build && (line == table || line.starts_with("incremental"));
        let is_dotted = table.is_empty()
            && (line.starts_with("profile.") || line.starts_with("build.incremental"));
        table.starts_with("[profile") || is_incremental || is_dotted
    });
    lines.flat_map(|line| [line, "\n"]).collect()
}

/// The name of the profile, which is that of the folder around `build`.
fn profile(output: &Path) -> &str {
    let is_build = |folder: &&Path| folder.file_name().is_some_and(|name| name == "build");
    let folder = output.ancestors().find(is_build).and_then(Path::parent);
    let name = folder.and_then(Path::file_name).and_then(OsStr::to_str);
    match name.expect("Cargo builds in the folder of a profile") {
        "debug" => "dev",
        name => name,
    }
}

/// Whether Cargo builds in a folder for `platform`, as it does when that is given to it.
fn is_in_folder_of(output: &Path, platform: &str) -> bool {
    let is_build = |folder: &&Path| folder.file_name().is_some_and(|name| name == "build");
    let profile = output.ancestors().find(is_build).and_then(Path::parent);
    let folder = profile.and_then(Path::parent).and_then(Path::file_name);
    folder.is_some_and(|name| name == platform)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_urls_that_someone_signs_in_with() {
        for url in [
            "https://ann:secret@example.com/bevy",
            "https://token@example.com/bevy?branch=main#0a1b",
            "git+https://token@example.com",
            "ssh://git:secret@example.com/bevy",
        ] {
            let line = format!("0editor v0.1.0\n1bevy v0.20.0 ({url})\tpng\n");
            assert_eq!(server_with_password(&line), Some("example.com"), "{url}");
            let lock = format!("name = \"bevy\"\nsource = \"{url}\"\n");
            assert_eq!(server_with_password(&lock), Some("example.com"), "{url}");
        }
        for url in [
            "https://example.com/bevy?branch=a@b",
            "git+ssh://git@example.com/bevy",
            "registry+https://github.com/rust-lang/crates.io-index",
            "https://example.com/\nauthors = [\"Ann <ann@example.com>\"]",
        ] {
            assert_eq!(server_with_password(url), None, "{url}");
        }
    }

    #[test]
    fn keeps_only_the_settings_that_change_how_crates_are_named() {
        let text = "build.incremental = true\nbuild.jobs = 3\nprofile.dev.debug = 1\n[build]\njobs = 2\n\
            incremental = false\n[registries.own]\ntoken = \"secret\"\n[profile.release]\nlto = true\n[env]\nA = \"b\"\n";
        assert_eq!(
            settings(text),
            "build.incremental = true\nprofile.dev.debug = 1\n[build]\nincremental = false\n[profile.release]\nlto = true\n"
        );
    }

    #[test]
    fn reads_the_profile_and_the_platform_from_the_folder() {
        let release = Path::new("/build/target/release/build/editor/0a1b/out");
        assert_eq!(profile(release), "release");
        assert!(!is_in_folder_of(release, "x86_64-unknown-linux-gnu"));
        let debug = Path::new("/target/x86_64-unknown-linux-gnu/debug/build/editor-0a1b/out");
        assert_eq!(profile(debug), "dev");
        assert!(is_in_folder_of(debug, "x86_64-unknown-linux-gnu"));
    }
}
