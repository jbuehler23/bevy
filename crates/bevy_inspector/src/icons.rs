//! The asset paths of the icons the inspector embeds.
//!
//! Each is an SVG document, for use with [`panel_icon`] and
//! [`SvgIcon`](bevy_feathers::display::SvgIcon). [`InspectorPlugin`](crate::InspectorPlugin) embeds
//! them, so they load in any app that adds it.

use bevy_app::App;
use bevy_asset::embedded_asset;
use bevy_feathers::display::icon;
use bevy_picking::Pickable;
use bevy_scene::prelude::*;
use bevy_ui::{px, Node};

/// The width and height the icons are drawn for, in logical pixels.
pub const ICON_SIZE: f32 = 16.0;

/// Shows one of the icons at [`ICON_SIZE`] in the color of the text.
pub fn panel_icon(svg: &'static str) -> impl Scene {
    bsn! {
        @icon(svg)
        Node {
            width: px(ICON_SIZE),
            height: px(ICON_SIZE),
            flex_shrink: 0.0,
        }
        Pickable::IGNORE
    }
}

macro_rules! icons {
    ($($(#[$doc:meta])* $name:ident = $file:literal;)*) => {
        $(
            $(#[$doc])*
            pub const $name: &str =
                concat!("embedded://bevy_inspector/assets/icons/", $file, ".svg");
        )*

        pub(crate) fn embed_icons(app: &mut App) {
            $(
                embedded_asset!(app, concat!("assets/icons/", $file, ".svg"));
                embedded_asset!(app, concat!("assets/icons/", $file, ".svg.meta"));
            )*
        }

        #[cfg(test)]
        const ALL: &[&str] = &[$($name),*];
    };
}

icons! {
    /// The icon of the entity tree panel.
    ENTITIES_PANEL = "pane-relation-view";
    /// The icon of the details panel.
    DETAILS_PANEL = "pane-components-view";
    /// The icon of the resource list panel.
    RESOURCES_PANEL = "pane-components-view-alt";
    /// The icon of a pane that lists files.
    ASSETS_PANEL = "pane-assets-view";
    /// The icon of a pane that shows the app's scene.
    SCENE_VIEW = "pane-3d-scene-view";

    /// A dashed square, for selecting.
    SELECT = "select";
    /// Arrows in four directions, for moving.
    MOVE = "move";
    /// Two arrows around a square, for rotating.
    ROTATE = "rotate";
    /// Arrows out of a square, for scaling.
    SCALE = "scale";
    /// The axes of the world.
    ORIENTATION_GLOBAL = "orientation-global";
    /// The axes of an entity.
    ORIENTATION_LOCAL = "orientation-local";
    /// The axes of the view.
    ORIENTATION_VIEW = "orientation-view";
    /// A magnet, for snapping.
    SNAP = "snap";
    /// A ruler, for distances.
    MEASURE = "measure";
    /// A circle over a square, for what is drawn over a scene.
    OVERLAYS = "overlays";
    /// Axes that stand on a plane, for the ground grid.
    GROUND_PLANE = "ground-plane";
    /// An open eye, for what is shown.
    EYE = "eye";
    /// A closed eye, for what is hidden.
    EYE_CLOSED = "eye-closed";

    /// A triangle that points right, for playing.
    PLAY = "play";
    /// Two bars, for pausing.
    PAUSE = "pause";
    /// A bar and a triangle, for running a single frame.
    TIME_STEP = "time-step";

    /// A funnel, for filtering.
    FILTER = "filter";
    /// A cross in a circle, for errors.
    CIRCLE_X = "circle-x";
    /// An exclamation mark in a triangle, for warnings.
    TRIANGLE_ALERT = "triangle-alert";
    /// A question mark in a circle, for help.
    CIRCLE_HELP = "circle-help";
    /// A page with a plus, for a new file.
    FILE_NEW = "file-new";
    /// A disk, for saving.
    FILE_SAVE = "file-save";

    /// A camera.
    CAMERA = "camera";
    /// A light.
    LIGHT = "light";
    /// A mesh.
    MESH = "mesh";
    /// A volume.
    VOLUME = "volume";
    /// A source of sound.
    AUDIO_SOURCE = "audio-source";
    /// An entity that has nothing but a place.
    EMPTY = "empty";
    /// Two links of a chain.
    LINK = "link";
    /// A relation between a parent and a child.
    RELATION_PARENT_CHILD = "relation-parent-child";
    /// A relation that goes both ways.
    RELATION_BOTH_WAYS = "relation-both-ways";
}

#[cfg(test)]
mod tests {
    use bevy_asset::{AssetApp, AssetServer, Assets, Handle};
    use bevy_image::{Svg, SvgDocumentLoader};

    use super::*;
    use crate::InspectorPlugin;

    #[test]
    fn every_icon_is_a_document_that_loads() {
        let mut app = crate::inspector_test_app();
        app.init_asset_loader::<SvgDocumentLoader>()
            .add_plugins(InspectorPlugin);
        let assets = app.world().resource::<AssetServer>().clone();
        let icons = ALL.iter().map(|path| (*path, assets.load(*path)));
        let icons = icons.collect::<Vec<(_, Handle<Svg>)>>();
        for _ in 0..1000 {
            app.update();
            if icons.iter().all(|(_, icon)| assets.is_loaded(icon)) {
                break;
            }
            std::thread::sleep(core::time::Duration::from_millis(1));
        }
        let svgs = app.world().resource::<Assets<Svg>>();
        for (path, icon) in &icons {
            assert!(svgs.contains(icon), "{path} is not loaded");
        }
    }
}
