//! Runs other programs, such as `cargo`.

use core::fmt;
use std::{
    ffi::{OsStr, OsString},
    path::Path,
    process::{Command, ExitStatus, Stdio},
};

use anyhow::Context;
use cargo::install::AutoInstall;

pub(crate) mod cargo;
pub(crate) mod rustup;

/// A package that `cargo install` can install.
#[derive(Debug, Default)]
pub(crate) struct Package {
    /// The name of the package.
    pub(crate) name: OsString,
}

/// A [`Command`] that can install its program.
pub(crate) struct CommandExt {
    /// The package that the program can be installed with.
    package: Option<Package>,
    inner: Command,
}

impl CommandExt {
    /// Creates a command for the given program.
    pub(crate) fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Self {
            package: None,
            inner: Command::new(program),
        }
    }

    /// Defines the package that is installed when the program is missing.
    pub(crate) fn require_package(&mut self, package: Package) -> &mut Self {
        self.package = Some(package);
        self
    }

    /// Adds an argument.
    pub(crate) fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Self {
        self.inner.arg(arg);
        self
    }

    /// Adds multiple arguments.
    pub(crate) fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.inner.args(args);
        self
    }

    /// Sets an environment variable, or removes it without a value.
    pub(crate) fn env<K, V>(&mut self, key: K, value: Option<V>) -> &mut Self
    where
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        match value {
            Some(value) => self.inner.env(key, value),
            None => self.inner.env_remove(key),
        };
        self
    }

    /// Sets the folder to run in.
    pub(crate) fn current_dir(&mut self, folder: &Path) -> &mut Self {
        self.inner.current_dir(folder);
        self
    }

    /// Runs the command, waits for it to succeed and returns what it writes to the standard output.
    pub(crate) fn output(&mut self) -> anyhow::Result<Vec<u8>> {
        let output = self.inner.stderr(Stdio::inherit()).output();
        let output = output.with_context(|| format!("cannot run `{self}`"))?;
        anyhow::ensure!(
            output.status.success(),
            "`{self}` failed with {}",
            output.status
        );
        Ok(output.stdout)
    }

    /// Runs the command and waits for it to succeed. When it fails because its program is missing,
    /// installs that and tries again.
    pub(crate) fn ensure_status(
        &mut self,
        auto_install: AutoInstall,
    ) -> anyhow::Result<ExitStatus> {
        let mut status = self.inner.status();
        if !status.as_ref().is_ok_and(ExitStatus::success)
            && let Some(package) = &self.package
            && cargo::install::if_needed(self.inner.get_program(), package, auto_install)?
        {
            status = self.inner.status();
        }
        let status = status.with_context(|| format!("cannot run `{self}`"))?;
        anyhow::ensure!(status.success(), "`{self}` failed with {status}");
        Ok(status)
    }
}

impl fmt::Display for CommandExt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.inner.get_program().to_string_lossy())?;
        self.inner
            .get_args()
            .try_for_each(|arg| write!(f, " {}", arg.to_string_lossy()))
    }
}
