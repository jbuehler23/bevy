//! Records what the crate is built from, for libraries and programs that must be built alike.

#[path = "src/source.rs"]
mod source;

use std::{env, path::Path, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/source.rs");
    let mut record = [""; 7].map(str::to_owned);
    if env::var_os("CARGO_FEATURE_SHARED").is_some() {
        let source = source::read(Path::new(env!("CARGO_MANIFEST_DIR")));
        for path in &source.watched {
            println!("cargo::rerun-if-changed={}", path.display());
        }
        let variable = |name: &str| env::var(name).unwrap_or_default();
        record = [
            source.commit.unwrap_or_default(),
            source.changes.unwrap_or_default(),
            compiler(&variable("RUSTC")),
            variable("OPT_LEVEL"),
            variable("DEBUG"),
            variable("CARGO_ENCODED_RUSTFLAGS").replace('\x1f', " "),
            variable("CARGO_CFG_TARGET_FEATURE"),
        ];
    }
    let names = [
        "COMMIT",
        "CHANGES",
        "RUSTC",
        "OPT_LEVEL",
        "DEBUG_INFO",
        "RUSTFLAGS",
        "TARGET_FEATURES",
    ];
    for (name, value) in names.iter().zip(record) {
        println!("cargo::rustc-env=BEVY_BUILD_{name}={value}");
    }
    println!(
        "cargo::rustc-env=BEVY_BUILD_TARGET={}",
        env::var("TARGET").unwrap_or_default()
    );
}

fn compiler(rustc: &str) -> String {
    let output = Command::new(rustc)
        .arg("-vV")
        .output()
        .expect("the compiler tells its version");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let version = lines.next().unwrap_or_default();
    let llvm = lines.find(|line| line.starts_with("LLVM"));
    format!("{version}, {}", llvm.unwrap_or_default())
}
