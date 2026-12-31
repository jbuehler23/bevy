//! The arguments of the program.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// What the program is asked to do.
#[derive(Debug, PartialEq)]
pub enum Arguments {
    /// Open a project, or ask for one.
    Edit {
        /// The folder of the project.
        folder: Option<PathBuf>,
        /// The `.bext` files of the extensions to load.
        extensions: Vec<PathBuf>,
    },
    /// Describe what the program is built from.
    BuildInfo,
    /// Open the extension in this `.bext` file and say whether it fits.
    CheckExtension(PathBuf),
    /// Show how the program is used.
    Help,
}

const EXTENSION: &str = "--extension";

impl Arguments {
    /// How the program is used.
    pub const USAGE: &str = "usage: bevy-editor [--extension <file.bext>]... [folder]
       bevy-editor --build-info
       bevy-editor --check-extension <file.bext>";

    /// Reads the arguments after the name of the program, or returns `None` when they are wrong.
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut arguments = arguments.into_iter();
        let mut project = None;
        let mut extensions = Vec::new();
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--help" | "-h") => return Some(Self::Help),
                Some("--build-info") => return Some(Self::BuildInfo),
                Some("--check-extension") => {
                    return Some(Self::CheckExtension(arguments.next()?.into()));
                }
                Some(EXTENSION) => extensions.push(absolute(Path::new(&arguments.next()?))),
                Some(flag) if flag.starts_with('-') => return None,
                _ if project.is_some() => return None,
                _ => project = Some(argument.into()),
            }
        }
        Some(Self::Edit {
            folder: project,
            extensions,
        })
    }

    /// The arguments that [`parse`](Self::parse) reads as the same project and extensions.
    pub fn to_args(&self) -> Vec<OsString> {
        let Self::Edit { folder, extensions } = self else {
            return Vec::new();
        };
        let extensions = extensions
            .iter()
            .flat_map(|extension| [EXTENSION.into(), extension.clone().into()]);
        let folder = folder.iter().map(|folder| absolute(folder).into());
        extensions.chain(folder).collect()
    }
}

/// The path as seen from every working folder. It never starts with a dash.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Option<Arguments> {
        Arguments::parse(arguments.iter().map(OsString::from))
    }

    #[test]
    fn reads_the_project_and_the_extensions_in_any_order() {
        let expected = Arguments::Edit {
            folder: Some("/game".into()),
            extensions: vec!["/a".into(), "/b".into()],
        };
        for arguments in [
            ["--extension", "/a", "--extension", "/b", "/game"],
            ["/game", "--extension", "/a", "--extension", "/b"],
        ] {
            assert_eq!(parse(&arguments).as_ref(), Some(&expected));
        }
        let none = Arguments::Edit {
            folder: None,
            extensions: Vec::new(),
        };
        assert_eq!(parse(&[]), Some(none));
    }

    #[test]
    fn a_restart_keeps_the_extensions() {
        let Some(Arguments::Edit { extensions, .. }) =
            parse(&["--extension", "relative", "--extension", "/b", "/first"])
        else {
            panic!("the arguments are right");
        };
        assert_eq!(
            extensions[0],
            std::env::current_dir().unwrap().join("relative")
        );
        let next = Arguments::Edit {
            folder: Some("/second".into()),
            extensions,
        };
        assert_eq!(Arguments::parse(next.to_args()), Some(next));
    }

    #[test]
    fn wrong_arguments_are_not_read() {
        for arguments in [
            ["a", "b"].as_slice(),
            &["--extension"],
            &["--check-extension"],
            &["--other"],
        ] {
            assert_eq!(parse(arguments), None);
        }
        assert_eq!(parse(&["-h"]), Some(Arguments::Help));
        assert_eq!(parse(&["--build-info"]), Some(Arguments::BuildInfo));
        assert_eq!(
            parse(&["--check-extension", "/a"]),
            Some(Arguments::CheckExtension("/a".into()))
        );
    }
}
