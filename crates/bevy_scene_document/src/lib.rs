#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(
    html_logo_url = "https://bevy.org/assets/icon.png",
    html_favicon_url = "https://bevy.org/assets/icon.png"
)]

//! Keeps the text of a `.bsn` scene as a tree of entities that a tool can edit, and spawns a preview
//! of it.
//!
//! [`open_scene`] makes one entity with a [`SceneNode`] for each entity the text describes. A node
//! holds its entries as they were parsed, with their comments, so entries of types the app does not
//! have are kept. [`scene_text`] prints the tree as text again. The entities of the tree have none
//! of the components they describe.
//!
//! The preview is spawned for a scene with the [`PreviewScene`] component. Each entity of it is a
//! [`PreviewOf`] its entity in the tree. Changes to the tree reach the preview, and nothing that
//! happens to the preview reaches the tree. What cannot be previewed is listed in [`SceneProblems`].
//!
//! The tree is changed by changing a [`SceneNode`], or with [`edit_component`], which works on the
//! reflected value of a component, and with the functions that place entities, such as
//! [`move_scene_entity`].
//!
//! Entries of types that the app does not have can still be edited if [`SceneTypes`] has a description
//! of the type. Their value is made of dynamic values, and they are not in the preview. A type that the
//! app has with other fields or variants than described is edited in the same way, and is in the preview
//! without what the type of the app lacks.
//!
//! An asset that is written in a scene, as in `Mesh3d(asset_value(Sphere { radius: 1.0 }))`, is an
//! [`AssetValue`] in the value of a component. Its fields are edited like any others.
//!
//! [`open_asset`] opens a file with a single asset in the same way.
//!
//! [`edit_scene`] makes such changes a step that [`undo_scene_edit`] takes back.

extern crate alloc;

mod asset_document;
mod asset_values;
mod described;
mod edit;
mod history;
mod preview;
mod resolve;
mod snapshot;
mod tree;
mod update;
mod value;

#[cfg(test)]
mod tests;

pub use asset_document::{asset_text, open_asset, AssetDocument};
pub use described::{DescribedPart, SceneTypes};
pub use edit::*;
pub use history::*;
pub use preview::*;
pub use resolve::{scene_parts, ComponentPart, ScenePart};
pub use snapshot::EntitySnapshot;
pub use tree::*;
pub use update::update_scene_text;
pub use value::{value_text, value_to_bsn, UnwritableValue};

pub use bevy_bsn::types::{BsnRoot, BsnValue};
pub use bevy_remote::schemas::asset_value::AssetValue;
