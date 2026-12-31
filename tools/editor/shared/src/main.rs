//! The program of the Bevy editor.

use std::process::ExitCode;

use editor::Sources;

fn main() -> ExitCode {
    editor::run(Some(Sources {
        profile: env!("EDITOR_PROFILE"),
        platform: env!("EDITOR_PLATFORM"),
        environment: include_str!(concat!(env!("OUT_DIR"), "/environment")),
        configuration: include_str!(concat!(env!("OUT_DIR"), "/configuration")),
        states: include_str!(concat!(env!("OUT_DIR"), "/states")),
        crates: include_str!(concat!(env!("OUT_DIR"), "/crates")),
        manifest: include_str!("../Cargo.toml"),
        lock_file: include_str!("../Cargo.lock"),
    }))
}
