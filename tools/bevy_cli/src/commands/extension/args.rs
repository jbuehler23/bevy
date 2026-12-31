use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::external_cli::cargo::install::AutoInstall;

/// The arguments of `bevy extension`.
#[derive(Args)]
pub struct ExtensionArgs {
    /// What to do.
    #[command(subcommand)]
    pub subcommand: ExtensionSubcommands,
}

/// The subcommands of `bevy extension`.
#[derive(Subcommand)]
pub enum ExtensionSubcommands {
    /// Build an extension for an editor and pack it into a `.bext` file
    ///
    /// The extension is built with the Bevy, the compiler, the settings and the crate versions of the editor.
    /// Then the editor opens the new library without a window, to see whether it fits. That runs only code
    /// that was just built: the part of the extension and its dependencies that is for the start of a
    /// library.
    ///
    /// Like every compiled program, the library contains absolute paths of this computer, which can have your
    /// user name in them.
    Pack(PackArgs),
}

/// The arguments of `bevy extension pack`.
#[derive(Args)]
pub struct PackArgs {
    /// The folder of the extension
    #[arg(default_value = ".")]
    pub folder: PathBuf,

    /// The program of the editor to build for
    #[arg(long, env = "BEVY_EDITOR", default_value = "bevy-editor")]
    pub editor: PathBuf,

    /// The folder for the `.bext` file [default: the target folder of the extension]
    #[arg(long)]
    pub output: Option<PathBuf>,

    /// Confirm all prompts automatically
    #[arg(long = "yes")]
    pub confirm_prompts: bool,
}

impl PackArgs {
    /// Whether to install missing programs without asking.
    pub(crate) fn auto_install(&self) -> AutoInstall {
        if self.confirm_prompts {
            AutoInstall::Always
        } else {
            AutoInstall::AskUser
        }
    }
}
