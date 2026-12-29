//! The asset paths of the pane icons the inspector embeds.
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
