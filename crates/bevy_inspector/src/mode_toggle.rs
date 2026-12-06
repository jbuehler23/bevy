//! The Edit and Preview toggle of the inspector.

use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    hierarchy::Children,
    system::{Query, Res},
};
use bevy_feathers::{
    controls::{ButtonVariant, FeathersButton},
    display::caption,
    rounded_corners::RoundedCorners,
};
use bevy_operations::RunOperation;
use bevy_scene::prelude::*;
use bevy_ui::{px, AlignItems, FlexDirection, Node};

use crate::{operations::SetInspectorMode, InspectorMode};

#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct ModeToggle(pub(crate) InspectorMode);

pub(crate) fn sync_mode_toggles(
    mode: Res<InspectorMode>,
    mut toggles: Query<(&ModeToggle, &mut ButtonVariant)>,
) {
    for (toggle, mut variant) in &mut toggles {
        variant.set_if_neq(ButtonVariant::selected(toggle.0 == *mode));
    }
}

/// A pair of buttons that run [`SetInspectorMode`] for Edit and Preview, with the button of the
/// current [`InspectorMode`] selected.
pub fn mode_toggle() -> impl Scene {
    let edit = RunOperation::new::<SetInspectorMode>()
        .with_args(SetInspectorMode::args(InspectorMode::Edit))
        .with_label("Edit Mode");
    let preview = RunOperation::new::<SetInspectorMode>()
        .with_args(SetInspectorMode::args(InspectorMode::Preview))
        .with_label("Preview Mode");
    bsn! {
        Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Center,
            column_gap: px(1),
        }
        Children [
            @FeathersButton {
                @caption: bsn! { @caption("Edit") },
                @corners: RoundedCorners::Left,
            }
            ModeToggle(InspectorMode::Edit)
            edit
            --
            @FeathersButton {
                @caption: bsn! { @caption("Preview") },
                @corners: RoundedCorners::Right,
            }
            ModeToggle(InspectorMode::Preview)
            preview
        ]
    }
}
