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
//! [`ExtensionInfo::write`] puts the compiled library into a folder, together with an
//! [`extension.json`](ExtensionInfo::FILE) that holds its [`ExtensionInfo`]. The editor loads that
//! folder with [`load_editor_extensions`](EditorExtensionAppExt::load_editor_extensions).
//!
//! # Safety
//!
//! Rust has no stable binary interface, so a library only works in an editor built from the same
//! source, with the same compiler and settings, where both use one shared Bevy library. The [`Build`]
//! in the metadata is compared with the editor's before the library is opened, because opening it runs
//! code. A library that passes runs with all rights of the editor and can do anything the editor can.
//!
//! An extension must not set a `#[global_allocator]`. It is never unloaded, since values with its
//! functions stay in the world.

extern crate alloc;

mod build_info;
#[cfg(feature = "shared")]
mod library;
mod load;
mod metadata;
#[doc(hidden)]
pub mod record;
#[cfg(test)]
mod source;
#[cfg(test)]
mod tests;

pub use build_info::*;
pub use load::*;
pub use metadata::*;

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
            const RECORD: &[&[&str]] = &[
                &[
                    env!("CARGO_PKG_NAME"),
                    env!("CARGO_PKG_VERSION"),
                    env!("CARGO_PKG_AUTHORS"),
                    env!("CARGO_PKG_DESCRIPTION"),
                ],
                &$crate::record::BUILD,
                $features,
            ];

            #[unsafe(no_mangle)]
            pub static BEVY_EDITOR_EXTENSION_RECORD: [u8; $crate::record::length(RECORD)] =
                $crate::record::write(RECORD);

            #[unsafe(no_mangle)]
            pub fn bevy_editor_extension(app: &mut $crate::App) {
                $add(app);
            }
        };
    };
}
