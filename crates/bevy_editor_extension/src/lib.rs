#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! Loads extensions of the editor. An extension is a library with a Bevy
//! [`Plugin`](bevy_app::Plugin) that is compiled apart from the editor and loaded when it starts.
//!
//! # Writing one
//!
//! An extension is a crate in a workspace of its own, with the crate type `cdylib` and the
//! `bevy_editor_extensions` feature of `bevy`:
//!
//! ```ignore
//! use bevy::prelude::*;
//!
//! struct HelloPlugin;
//!
//! impl Plugin for HelloPlugin {
//!     fn build(&self, app: &mut App) {
//!         app.add_systems(Startup, || info!("Hello"));
//!     }
//! }
//!
//! bevy::editor_extension!(HelloPlugin);
//! ```
//!
//! `bevy extension pack` builds the library for an editor and packs it into a `.bext` file, together
//! with its [`ExtensionInfo`]. The editor loads that file with
//! [`load_editor_extensions`](EditorExtensionAppExt::load_editor_extensions).
//!
//! # Installed extensions
//!
//! An [`ExtensionStore`] keeps the packages that a user has installed. It lists them together with the
//! extensions a project uses, and what is in the way of each. A project only names extensions. One is
//! loaded when the user has installed it and trusts the content of its package. One that was starting
//! when an editor ended is left off until the user wants to try it again, see [`ExtensionStart`].
//!
//! # Safety
//!
//! Rust has no stable binary interface, so a library only works in an editor built from the same
//! source, with the same compiler and settings, where both use one shared Bevy library. A library
//! carries a record with its [`Build`]. It is compared with the metadata and with the editor before the
//! library is opened, because opening it runs code. A library that passes runs with all rights of the
//! editor and can do anything the editor can, so only load ones whose author you trust.
//!
//! Two extensions can have a crate in common that Bevy does not have. When it is from a folder or the
//! branch of a repository, its version does not tell which files it was built from. The metadata names
//! the state of each such [`ExtensionCrate`], and an extension with another state than one that is
//! loaded, or than the editor has, is refused.
//!
//! An extension must not set a `#[global_allocator]`. It is never unloaded, since values with its
//! functions stay in the world. A panic while its plugin is added is reported. One in the `finish` or
//! `cleanup` of the plugin or in one of its systems ends the editor, as it does for the editor's own.
//!
//! # Privacy
//!
//! A compiled library has the absolute paths of source files in it, for the messages of panics. They can
//! contain the name of a user of the computer that built it.

extern crate alloc;

mod build_info;
mod cache;
#[doc(hidden)]
pub mod folder;
#[cfg(feature = "shared")]
mod library;
mod load;
mod metadata;
mod package;
#[doc(hidden)]
pub mod record;
#[cfg(test)]
mod source;
mod start;
mod store;
#[cfg(test)]
mod tests;

pub use build_info::*;
pub use load::*;
pub use metadata::*;
pub use start::ExtensionStart;
pub use store::*;

#[doc(hidden)]
pub use bevy_app::App;

/// Crates that are only dependencies for the features they turn on.
#[cfg(feature = "shared")]
use {approx as _, bytemuck as _, crossbeam_utils as _, disqualified as _, glam as _};

/// Exports the function that adds an extension to the editor. Use `bevy::editor_extension!`, which knows the features of Bevy.
#[doc(hidden)]
#[macro_export]
macro_rules! __export_extension {
    ($add:expr, $features:expr) => {
        const _: () = {
            const ABOUT: $crate::record::About = $crate::record::About {
                name: env!("CARGO_PKG_NAME"),
                version: env!("CARGO_PKG_VERSION"),
                features: $features,
                crates: option_env!("BEVY_EXTENSION_CRATES"),
            };

            #[unsafe(no_mangle)]
            pub static BEVY_EDITOR_EXTENSION_RECORD: [u8; $crate::record::length(&ABOUT)] =
                $crate::record::write(&ABOUT);

            #[unsafe(no_mangle)]
            pub fn bevy_editor_extension(app: &mut $crate::App) {
                $add(app);
            }
        };
    };
}
