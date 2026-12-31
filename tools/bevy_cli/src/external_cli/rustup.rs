//! Finds and installs Rust toolchains with `rustup`.

use std::{
    env,
    ffi::OsString,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::Context;

use super::{cargo::install::AutoInstall, CommandExt};

fn program() -> OsString {
    env::var_os("BEVY_CLI_RUSTUP").unwrap_or("rustup".into())
}

/// The version of a compiler and the platform it runs on.
#[derive(Debug, PartialEq)]
pub(crate) struct Compiler {
    /// The first line of `rustc -vV` and its line about LLVM.
    pub(crate) version: String,
    pub(crate) host: String,
}

impl Compiler {
    fn read(text: &str) -> Option<Self> {
        let line = |start| text.lines().find(|line| line.starts_with(start));
        Some(Self {
            version: format!("{}, {}", line("rustc ")?, line("LLVM")?),
            host: line("host: ")?["host: ".len()..].to_owned(),
        })
    }

    /// Asks the compiler of `toolchain`, or the one that is used in `folder`.
    fn ask(toolchain: Option<&str>, folder: &Path) -> Option<Self> {
        let mut command = Command::new(env::var_os("RUSTC").unwrap_or("rustc".into()));
        command.arg("-vV").current_dir(folder);
        command.env("RUSTUP_AUTO_INSTALL", "0");
        if let Some(toolchain) = toolchain {
            command.env("RUSTUP_TOOLCHAIN", toolchain);
        }
        let output = command.stderr(Stdio::null()).output().ok()?;
        Self::read(str::from_utf8(&output.stdout).ok()?)
    }
}

/// A toolchain, and the name `rustup` has for it when it is not the one in use.
pub(crate) type Toolchain = (Compiler, Option<String>);

/// Finds the toolchain whose compiler has the version `wanted`, and offers to install a missing release.
pub(crate) fn find_toolchain(
    wanted: &str,
    folder: &Path,
    auto_install: AutoInstall,
) -> anyhow::Result<Toolchain> {
    let used = Compiler::ask(None, folder);
    if let Some(compiler) = used.filter(|compiler| compiler.version == wanted) {
        return Ok((compiler, None));
    }
    let find = |name: &str| {
        let compiler = Compiler::ask(Some(name), folder)?;
        (compiler.version == wanted).then(|| (compiler, Some(name.to_owned())))
    };
    let missing = || format!("the editor was built with `{wanted}`, which is not installed");
    let list = Command::new(program()).args(["toolchain", "list"]).output();
    let list = list.with_context(|| format!("{}. https://rustup.rs can install it", missing()))?;
    let list = String::from_utf8_lossy(&list.stdout);
    let names = list.lines().filter_map(|line| line.split(' ').next());
    if let Some(found) = names.filter(|name| !name.is_empty()).find_map(find) {
        return Ok(found);
    }

    let release = release(wanted).with_context(|| {
        format!(
            "{}. Install the toolchain that has it with `rustup toolchain install`",
            missing()
        )
    })?;
    let command = format!("rustup toolchain install {release}");
    anyhow::ensure!(
        auto_install.confirm(&format!("{}. Run `{command}`?", missing()))?,
        "{}. Install it with `{command}`",
        missing()
    );
    CommandExt::new(program())
        .args(["toolchain", "install", "--profile", "minimal", release])
        .ensure_status(auto_install)?;
    find(release).with_context(|| format!("the compiler of Rust {release} is not `{wanted}`"))
}

/// The number of a stable release in the version of a compiler.
fn release(version: &str) -> Option<&str> {
    let number = version.split(' ').nth(1)?;
    (!number.contains('-')).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VERSION: &str = "rustc 1.99.0 (0a1b2c3d4 2026-01-01)";

    #[test]
    fn reads_the_version_of_a_compiler() {
        let text = format!(
            "{VERSION}\nbinary: rustc\nhost: x86_64-unknown-linux-gnu\nrelease: 1.99.0\nLLVM version: 30.0.0\n"
        );
        let expected = Compiler {
            version: format!("{VERSION}, LLVM version: 30.0.0"),
            host: "x86_64-unknown-linux-gnu".to_owned(),
        };
        assert_eq!(Compiler::read(&text), Some(expected));
        assert_eq!(Compiler::read("error"), None);
    }

    #[test]
    fn only_stable_releases_can_be_installed_by_number() {
        assert_eq!(release(VERSION), Some("1.99.0"));
        assert_eq!(release("rustc 1.99.0-nightly (0a1b2c3d4 2026-01-01)"), None);
    }
}
