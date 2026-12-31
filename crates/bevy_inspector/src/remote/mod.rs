//! A source inspecting a separate running app over the Bevy Remote Protocol.
//!
//! The remote entities are mirrored into a separate [`World`], the [`RemoteWorld`], at their
//! remote ids. The entity tree and the details panel read that world instead of the local one, so
//! no local hook, observer or system ever sees remote data. See [`world`] for what is mirrored.
//!
//! The entity tree is polled with `world.query` for the components it needs only: [`Name`],
//! [`ChildOf`] and the label-defining components. A full poll reading every component runs when
//! entities the inspector has not seen appear, and at least every 10 seconds. It tells which
//! entities hold a reflected component, since the others, such as observers and systems, are not
//! mirrored. Answers are parsed off the main thread, and only what changed is written.
//!
//! The components of the selected entity are read with each poll, see [`RemoteValues`]. An edit of a field
//! is sent with `world.mutate_components`.
//!
//! Remote entities with the [`Disabled`] component are not shown, since `world.query` skips them.
//!
//! [`Name`]: bevy_ecs::name::Name
//! [`ChildOf`]: bevy_ecs::hierarchy::ChildOf
//! [`Disabled`]: bevy_ecs::entity_disabling::Disabled
//! [`World`]: bevy_ecs::world::World

mod apps;
mod source;
pub mod stepping;
mod values;
pub mod world;

#[cfg(test)]
pub(crate) use source::tests;

pub(crate) use apps::label as source_label;
pub use apps::{RemoteApp, RemoteApps};
pub use source::{
    poll_remote_connections, sync_remote_sources, sync_remote_worlds, RemoteConnection,
    RemoteConnectionState, RemoteConnections, RemoteSnapshot, RemoteSnapshots, RemoteSource,
};
pub use values::{
    change_remote_component, read_remote_value, RemoteComponent, RemoteType, RemoteValues,
};
pub(crate) use values::{remote_details, write_remote_field};
pub use world::{RemoteComponents, RemoteWorld, RemoteWorlds};
