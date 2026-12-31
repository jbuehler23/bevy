//! The menu of a component group, and the operation that copies the type path of its component.

use alloc::string::String;

use bevy_a11y::AccessibilityNode;
use bevy_clipboard::Clipboard;
use bevy_ecs::{
    component::Component,
    hierarchy::ChildOf,
    observer::On,
    query::With,
    reflect::{AppTypeRegistry, ReflectComponent},
    system::{Commands, InRef, Query},
    template::template,
    world::World,
};
use bevy_feathers::{
    constants::size,
    controls::{ButtonVariant, FeathersToolButton},
    display::caption,
};
use bevy_log::warn;
use bevy_operations::{
    args::OperationArgs,
    menu::OperationContextMenu,
    operation::{
        AvailabilitySystem, Operation, OperationOutcome, OperationParam, OperationSystem,
        ReasonSystem,
    },
};
use bevy_picking::backend::HitData;
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::{bsn, on, Scene};
use bevy_text::{FontSourceTemplate, FontWeight, TextFont};
use bevy_ui::{
    prelude::AccessibleLabel, px, ComputedNode, ComputedUiTargetCamera, Node, UiGlobalTransform,
    UiRect,
};
use bevy_ui_widgets::{Activate, ContextMenuRequest, Tooltip};

use super::DetailsIndex;

/// The button in the header of a component group that opens its context menu.
#[derive(Component, Debug, Default, Clone, Copy, Reflect)]
#[reflect(Component, Debug, Default, Clone)]
pub struct InspectorDetailsMenuButton;

const THREE_DOTS: &str = "\u{b7}\u{b7}\u{b7}";

pub(super) fn menu_button() -> impl Scene {
    bsn! {
        @dots_button("Component menu")
        InspectorDetailsMenuButton
    }
}

/// A button that opens the [`OperationContextMenu`] of the row it is in.
pub(super) fn dots_button(label: &'static str) -> impl Scene {
    bsn! {
        @FeathersToolButton {
            @caption: bsn! {
                @caption(THREE_DOTS)
                TextFont {
                    font: FontSourceTemplate::Families(bevy_feathers::constants::fonts::SANS),
                    font_size: size::HEADER_FONT,
                    weight: FontWeight::BOLD,
                }
            },
            @variant: ButtonVariant::Plain,
        }
        Node {
            width: size::ICON_BUTTON,
            min_width: size::ICON_BUTTON,
            height: size::ICON_BUTTON,
            padding: UiRect::all(px(0)),
            flex_shrink: 0.0,
        }
        AccessibilityNode(accesskit::Node::new(accesskit::Role::Button))
        template(move |_| Ok(AccessibleLabel::new(label)))
        Tooltip
        on(open_menu)
    }
}

/// Opens the context menu of the row that the button is in, below the button.
fn open_menu(
    activate: On<Activate>,
    parents: Query<&ChildOf>,
    menus: Query<(), With<OperationContextMenu>>,
    nodes: Query<(&ComputedNode, &UiGlobalTransform, &ComputedUiTargetCamera)>,
    mut commands: Commands,
) {
    let button = activate.entity;
    let Some(entity) = parents
        .iter_ancestors(button)
        .find(|entity| menus.contains(*entity))
    else {
        return;
    };
    let Ok((node, transform, camera)) = nodes.get(button) else {
        return;
    };
    let corner = transform.translation + 0.5 * node.size();
    commands.trigger(ContextMenuRequest {
        entity,
        target: button,
        position: corner * node.inverse_scale_factor,
        hit: camera
            .get()
            .map(|camera| HitData::new(camera, 0.0, None, None)),
    });
}

/// The type path of the component with `key` on the entity the details panel shows.
///
/// Returns `None` if the component's type is not registered.
pub(super) fn type_path_of(world: &World, key: &str) -> Option<String> {
    let selection = world.get_resource::<DetailsIndex>()?.selection.clone()?;
    #[cfg(feature = "remote")]
    if let crate::InspectorSource::Remote(_) = selection.source {
        let values = world.get_resource::<crate::remote::RemoteValues>()?;
        return values.get(key).map(|component| component.type_path.clone());
    }
    let inspected = crate::world_to_inspect(world, &selection.source);
    let registry = inspected.get_resource::<AppTypeRegistry>()?.read();
    let registration = registry.get_with_type_path(key)?;
    Some(String::from(registration.type_info().type_path()))
}

/// Copies the type path of a component to the clipboard.
pub struct CopyTypePath;

impl Operation for CopyTypePath {
    const ID: &'static str = "inspector.component.copy_type_path";
    const LABEL: &'static str = "Copy Type Path";
    const DESCRIPTION: &'static str = "Copies the type path of the component to the clipboard";
    const PARAMETERS: &'static [OperationParam] = &[OperationParam::new::<String>(
        "component",
        "The type path of the component",
    )];

    fn system() -> OperationSystem {
        OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
            let key = args.required::<String>("component");
            let Some(text) = type_path_of(world, key) else {
                return OperationOutcome::Canceled;
            };
            let Some(mut clipboard) = world.get_resource_mut::<Clipboard>() else {
                warn!("The type path of {key} could not be copied: no clipboard.");
                return OperationOutcome::Canceled;
            };
            match clipboard.set_text(text) {
                Ok(()) => OperationOutcome::Finished,
                Err(error) => {
                    warn!("The type path of {key} could not be copied: {error}");
                    OperationOutcome::Canceled
                }
            }
        })
    }

    fn run_if() -> Option<AvailabilitySystem> {
        Some(AvailabilitySystem::new(
            |InRef(args): InRef<OperationArgs>, world: &World| {
                args.get::<String>("component")
                    .is_some_and(|key| type_path_of(world, key).is_some())
            },
        ))
    }

    fn unavailable_reason() -> Option<ReasonSystem> {
        Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
            Some("The type of the component is not registered".into())
        }))
    }
}
