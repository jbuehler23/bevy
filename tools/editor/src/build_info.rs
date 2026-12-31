//! Describes what the program is built from, for tools that build extensions for it.

use bevy::editor::extension::{Build, ExtensionCrate, ExtensionError};
use serde::Serialize;

/// The number that is raised when the description changes.
const FORMAT: u32 = 2;

/// What the program is built from. The `build.rs` of the package in `shared` collects it.
#[derive(Serialize, Clone, Copy, Debug)]
pub struct Sources {
    /// The name of the Cargo profile.
    pub profile: &'static str,
    /// The platform that was given to Cargo with `--target`, or nothing.
    pub platform: &'static str,
    /// The variables that change how Cargo builds, as a line `name=value` for each.
    #[serde(serialize_with = "variables")]
    pub environment: &'static str,
    /// The lines of Cargo's configuration files that change how it names what it builds, separated by `\0`.
    /// Cargo prefers the later files.
    #[serde(serialize_with = "files")]
    pub configuration: &'static str,
    /// The output of `cargo tree --edges no-dev --prefix depth --format "{p}\t{f}"`.
    pub crates: &'static str,
    /// The crates that are not told apart by their version, as a JSON list of [`ExtensionCrate`]s.
    #[serde(serialize_with = "states")]
    pub states: &'static str,
    /// The `Cargo.toml` of the program.
    pub manifest: &'static str,
    /// The `Cargo.lock` of the program.
    pub lock_file: &'static str,
}

fn variables<S: serde::Serializer>(lines: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_map(lines.lines().filter_map(|line| line.split_once('=')))
}

fn files<S: serde::Serializer>(texts: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(texts.split('\0').filter(|text| !text.is_empty()))
}

fn states<S: serde::Serializer>(list: &str, serializer: S) -> Result<S::Ok, S::Error> {
    let crates: Vec<ExtensionCrate> =
        serde_json::from_str(list).map_err(serde::ser::Error::custom)?;
    crates.serialize(serializer)
}

/// The build of this program with its crates, unless it cannot load extensions.
pub fn own_build(sources: Option<&Sources>) -> Option<Build> {
    with_crates(bevy::editor_build!()?, sources)
}

fn with_crates(build: Build, sources: Option<&Sources>) -> Option<Build> {
    let states = sources.map_or("[]", |sources| sources.states);
    let crates = serde_json::from_str(states).ok()?;
    Some(Build { crates, ..build })
}

#[derive(Serialize)]
struct BuildInfo<'a> {
    format: u32,
    /// Where Bevy is from, as Cargo writes it.
    bevy: &'a str,
    build: &'a Build,
    #[serde(flatten)]
    sources: Sources,
}

#[derive(Serialize)]
struct Refusal<'a> {
    format: u32,
    error: &'a str,
}

/// Writes the description as JSON. A program that cannot load extensions gives the reason as `error`.
pub fn build_info(build: Option<Build>, sources: Option<Sources>) -> String {
    let text = match (&build, sources) {
        (Some(build), _) if !build.has_source() => {
            refusal(&ExtensionError::UnknownBevy.to_string())
        }
        (Some(build), Some(sources)) => serde_json::to_string_pretty(&BuildInfo {
            format: FORMAT,
            bevy: source_of_bevy(sources.crates).unwrap_or("crates.io"),
            build,
            sources,
        }),
        (None, _) => refusal(&ExtensionError::NoSharedBevy.to_string()),
        (_, None) => refusal("This editor does not know which crates it is built from."),
    };
    text.expect("the names in the description are text")
}

fn refusal(reason: &str) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&Refusal {
        format: FORMAT,
        error: reason,
    })
}

/// The folder or repository behind the name and version of Bevy.
fn source_of_bevy(crates: &str) -> Option<&str> {
    let line = crates.lines().find_map(|line| {
        line.trim_start_matches(|character: char| character.is_ascii_digit())
            .strip_prefix("bevy v")
    })?;
    let (package, _) = line.split_once('\t')?;
    let (_, source) = package.split_once(" (")?;
    source.strip_suffix(')')
}

#[cfg(test)]
mod tests {
    use bevy::editor::extension::record::BUILD;

    use super::*;

    const SOURCES: Sources = Sources {
        profile: "release",
        platform: "",
        environment: "CARGO_INCREMENTAL=0\nCARGO_ENCODED_RUSTFLAGS=-Cx=1\x1f-Cy\n",
        configuration: "[profile.release]\nlto = true\n\0profile.dev.debug = 1\n",
        states: r#"[{"name":"common","version":"0.1.0","source":"0a","content":"1b"}]"#,
        crates: "0shared v0.0.0 (/bevy/editor)\t\n1bevy v0.20.0 (/bevy)\tpng\n",
        manifest: "[package]",
        lock_file: "version = 4",
    };

    fn known_build() -> Build {
        Build {
            bevy_commit: "0a1b".to_owned(),
            bevy_changes: String::new(),
            ..Build::new(&BUILD, &["png"])
        }
    }

    fn read(build: Option<Build>, sources: Option<Sources>) -> serde_json::Value {
        serde_json::from_str(&build_info(build, sources)).unwrap()
    }

    #[test]
    fn describes_an_editor_that_loads_extensions() {
        let build = known_build();
        let info = read(Some(build.clone()), Some(SOURCES));
        assert_eq!(info["build"], serde_json::to_value(&build).unwrap());
        assert_eq!(info["format"], FORMAT);
        assert_eq!(info["bevy"], "/bevy");
        assert_eq!(info["profile"], "release");
        assert_eq!(info["platform"], "");
        assert_eq!(info["crates"], SOURCES.crates);
        assert_eq!(info["states"][0]["name"], "common");
        assert!(info["build"].get("crates").is_none());
        assert_eq!(info["configuration"][1], "profile.dev.debug = 1\n");
        assert_eq!(info["environment"]["CARGO_INCREMENTAL"], "0");
        let flags = &info["environment"]["CARGO_ENCODED_RUSTFLAGS"];
        assert_eq!(flags, "-Cx=1\x1f-Cy");
    }

    #[test]
    fn the_build_for_the_loader_has_the_crates_of_the_program() {
        let build = with_crates(known_build(), Some(&SOURCES)).unwrap();
        assert_eq!(build.crates.len(), 1);
        assert_eq!(build.crates[0].name, "common");
        assert_eq!(with_crates(known_build(), None), Some(known_build()));
    }

    #[test]
    fn an_editor_without_the_shared_library_gives_the_reason() {
        let info = read(None, Some(SOURCES));
        assert_eq!(info["format"], FORMAT);
        let reason = info["error"].as_str().unwrap();
        assert!(reason.contains("shared Bevy library"), "{reason}");
        assert!(info.get("build").is_none());
        let info = read(Some(known_build()), None);
        let reason = info["error"].as_str().unwrap();
        assert!(reason.contains("which crates"), "{reason}");
    }

    #[test]
    fn an_editor_whose_bevy_is_not_known_gives_the_reason() {
        let mut build = known_build();
        build.bevy_commit.clear();
        let info = read(Some(build), Some(SOURCES));
        let reason = info["error"].as_str().unwrap();
        assert!(reason.contains("which source its Bevy is from"), "{reason}");
    }

    #[test]
    fn names_the_reference_of_a_repository() {
        let crates = "0bevy v0.20.0 (https://example.com/bevy?branch=main#0a1b2c3d)\tpng\n";
        assert_eq!(
            source_of_bevy(crates),
            Some("https://example.com/bevy?branch=main#0a1b2c3d")
        );
        assert_eq!(source_of_bevy("0bevy v0.20.0\tpng\n"), None);
    }
}
