//! The asset paths of the icons the inspector embeds.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) embeds them, so they load in any app that adds it.

/// The icon of the entity tree panel.
pub const ENTITIES_PANEL: &str = "embedded://bevy_inspector/assets/icons/pane-relation-view.png";
/// The icon of the details panel.
pub const DETAILS_PANEL: &str = "embedded://bevy_inspector/assets/icons/pane-components-view.png";
/// The icon of the resource list panel.
pub const RESOURCES_PANEL: &str =
    "embedded://bevy_inspector/assets/icons/pane-components-view-alt.png";
/// The icon of a pane that shows the app's scene.
pub const SCENE_VIEW: &str = "embedded://bevy_inspector/assets/icons/pane-3d-scene-view.png";
/// The entity tree icon of an entity with a camera.
pub const CAMERA_ENTITY: &str = "embedded://bevy_inspector/assets/icons/primitive-camera.png";
/// The entity tree icon of an entity with a light.
pub const LIGHT_ENTITY: &str = "embedded://bevy_inspector/assets/icons/primitive-light.png";
/// The entity tree icon of an entity with a mesh.
pub const MESH_ENTITY: &str = "embedded://bevy_inspector/assets/icons/primitive-mesh.png";
/// The entity tree icon of an entity with an audio source.
pub const AUDIO_SOURCE_ENTITY: &str =
    "embedded://bevy_inspector/assets/icons/primitive-audio-source.png";
/// The entity tree icon of an entity no other icon matches.
pub const EMPTY_ENTITY: &str = "embedded://bevy_inspector/assets/icons/primitive-empty.png";
