//! Builds and packs extensions of the Bevy editor.

pub use args::*;

mod args;
mod crates;
mod editor;
mod pack;
mod package;
mod project;
mod settings;
mod sources;
mod state;

/// Runs a subcommand of `bevy extension`.
pub fn extension(args: &ExtensionArgs) -> anyhow::Result<()> {
    match &args.subcommand {
        ExtensionSubcommands::Pack(args) => pack::pack(args),
    }
}

#[cfg(test)]
mod tests {
    use std::{env, fs, path::PathBuf, process};

    /// A folder that is removed when the test ends.
    pub(super) struct TestFolder(pub(super) PathBuf);

    impl TestFolder {
        pub(super) fn new(name: &str) -> Self {
            let folder = env::temp_dir().join(format!("bevy_cli_{name}_{}", process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        pub(super) fn write(&self, file: &str, text: &str) -> PathBuf {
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
}
