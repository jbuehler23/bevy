//! Tooltips of controls bound to operations, laid out with `bevy_feathers`.

use alloc::string::{String, ToString};

use bevy_ecs::{entity::Entity, hierarchy::Children, world::World};
use bevy_feathers::{
    controls::FeathersTooltipContent,
    theme::{ThemeTextColor, ThemedText},
    tokens,
};
use bevy_operations::{
    keys::OperationKeymap,
    operation::Operation,
    registry::Operations,
    ui::{OperationUnavailableReason, RunOperation},
};
use bevy_scene::prelude::*;
use bevy_ui::{px, widget::Text, AlignSelf, FlexDirection, Node, UiRect, Val};
use bevy_ui_widgets::{popover::PopoverSide, Tooltip};

/// The parts of a tooltip that describes a control.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TooltipParts {
    /// The name of the control.
    pub label: Option<String>,
    /// The chord that does the same, dimmed at the end of the label's line.
    pub shortcut: Option<String>,
    /// What the control does.
    pub description: Option<String>,
    /// Why the control is disabled.
    pub reason: Option<String>,
}

impl TooltipParts {
    fn of_operation(world: &World, control: Entity, with_label: bool) -> Self {
        match world.get::<RunOperation>(control) {
            Some(run) => Self::of_run(world, control, run, with_label),
            None => Self::default(),
        }
    }

    fn of_run(world: &World, control: Entity, run: &RunOperation, with_label: bool) -> Self {
        let info = world
            .get_resource::<Operations>()
            .and_then(|operations| operations.get(&run.id));
        let shortcut = world
            .get_resource::<OperationKeymap>()
            .and_then(|keymap| keymap.chord_for(&run.id, &run.args));
        Self {
            label: info
                .filter(|_| with_label)
                .map(|info| info.label().to_string()),
            shortcut: shortcut
                .filter(|_| with_label)
                .map(|chord| chord.to_string()),
            description: info
                .map(|info| info.description().to_string())
                .filter(|description| !description.is_empty()),
            reason: world
                .get::<OperationUnavailableReason>(control)
                .map(ToString::to_string),
        }
    }

    fn scene(self) -> impl SceneList {
        let has_first_line = self.label.is_some() || self.shortcut.is_some();
        let label = self.label.map(|label| {
            bsn_list! {
                Text(label)
                ThemedText
            }
        });
        let shortcut = self.shortcut.map(|shortcut| {
            bsn_list! {
                Text(shortcut)
                ThemeTextColor(tokens::TEXT_DIM)
                Node {
                    margin: UiRect::left(Val::Auto),
                    padding: UiRect::left(px(16)),
                    flex_shrink: 0.0,
                }
            }
        });
        let first_line = has_first_line.then(|| {
            bsn_list! {
                Node {
                    flex_direction: FlexDirection::Row,
                    align_self: AlignSelf::Stretch,
                }
                ThemedText
                Children [
                    {label}
                    --
                    {shortcut}
                ]
            }
        });
        let description = self.description.map(|description| {
            bsn_list! {
                Text(description)
                ThemeTextColor(tokens::TEXT_DIM)
            }
        });
        let reason = self.reason.map(|reason| {
            bsn_list! {
                Text(reason)
                ThemeTextColor(tokens::TEXT_ACCENT)
            }
        });
        bsn_list! {
            {first_line}
            --
            {description}
            --
            {reason}
        }
    }
}

fn tooltip(
    side: PopoverSide,
    show_on_focus: bool,
    parts: impl Fn(Entity, &World) -> TooltipParts + Send + Sync + 'static,
) -> impl Scene {
    let (tooltip, content) = tooltip_bundle(side, show_on_focus, parts);
    bsn! {
        tooltip
        content
    }
}

/// The components of a tooltip, for an entity that exists already.
pub(crate) fn tooltip_bundle(
    side: PopoverSide,
    show_on_focus: bool,
    parts: impl Fn(Entity, &World) -> TooltipParts + Send + Sync + 'static,
) -> (Tooltip, FeathersTooltipContent) {
    let content = FeathersTooltipContent::new(move |owner, world| parts(owner, world).scene());
    let tooltip = Tooltip {
        side,
        show_on_focus,
        ..Default::default()
    };
    (tooltip, content)
}

/// A tooltip for a control with a [`RunOperation`], showing the operation's label, the chord bound
/// to it, its description and why it is unavailable, as they are when the tooltip shows.
pub fn operation_tooltip(side: PopoverSide) -> impl Scene {
    tooltip(side, true, |control, world| {
        TooltipParts::of_operation(world, control, true)
    })
}

/// A tooltip like [`operation_tooltip`] for a control that does the same as the operation `O` without
/// a [`RunOperation`].
pub fn tooltip_of<O: Operation>(side: PopoverSide) -> impl Scene {
    let run = RunOperation::new::<O>();
    tooltip(side, true, move |control, world| {
        TooltipParts::of_run(world, control, &run, true)
    })
}

/// The tooltip of a menu item with a [`RunOperation`]. The item already shows its label and chord,
/// so it shows only the operation's description and why it is unavailable.
pub fn menu_item_tooltip() -> impl Scene {
    tooltip(PopoverSide::Right, false, |control, world| {
        TooltipParts::of_operation(world, control, false)
    })
}

/// A tooltip showing the parts `parts` returns when the tooltip shows, for a control that is not
/// bound to an operation.
pub fn described_tooltip(
    side: PopoverSide,
    parts: impl Fn(Entity, &World) -> TooltipParts + Send + Sync + 'static,
) -> impl Scene {
    tooltip(side, true, parts)
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use bevy_app::App;
    use bevy_ecs::prelude::*;
    use bevy_feathers::theme::ThemeToken;
    use bevy_input::keyboard::KeyCode;
    use bevy_operations::{keys::KeyChord, prelude::*};
    use bevy_scene::WorldSceneExt;

    use super::*;

    struct Jump;

    impl Operation for Jump {
        const ID: &'static str = "test.jump";
        const LABEL: &'static str = "Jump";
        const DESCRIPTION: &'static str = "Leaves the ground";

        fn system() -> OperationSystem {
            OperationSystem::new(|_: InRef<OperationArgs>| OperationOutcome::Finished)
        }

        fn run_if() -> Option<AvailabilitySystem> {
            Some(AvailabilitySystem::new(|_: InRef<OperationArgs>| false))
        }

        fn unavailable_reason() -> Option<ReasonSystem> {
            Some(ReasonSystem::new(|_: InRef<OperationArgs>| {
                Some("In the air".into())
            }))
        }
    }

    fn app() -> App {
        let mut app = crate::inspector_test_app();
        app.add_plugins(OperationsPlugin)
            .register_operation::<Jump>()
            .bind_operation::<Jump>(KeyChord::code(KeyCode::F2));
        app
    }

    fn texts(app: &mut App, control: Entity) -> Vec<(String, Option<ThemeToken>)> {
        let builder = app
            .world()
            .get::<FeathersTooltipContent>(control)
            .unwrap()
            .builder
            .clone();
        let content = builder(control, app.world());
        let root = app
            .world_mut()
            .spawn_scene(bsn! { Node Children [ {content} ] })
            .unwrap()
            .id();
        let world = app.world();
        let mut found = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(entity) = stack.pop() {
            if let Some(text) = world.get::<Text>(entity) {
                let color = world.get::<ThemeTextColor>(entity);
                found.push((text.0.clone(), color.map(|color| color.0.clone())));
            }
            if let Some(children) = world.get::<Children>(entity) {
                stack.extend(children.iter().rev());
            }
        }
        found
    }

    #[test]
    fn an_operation_tooltip_shows_the_label_chord_description_and_reason() {
        let mut app = app();
        let control = app
            .world_mut()
            .spawn_scene(bsn! { Node @operation_tooltip(PopoverSide::Top) })
            .unwrap()
            .insert(RunOperation::new::<Jump>())
            .id();
        app.update();
        assert_eq!(
            texts(&mut app, control),
            [
                ("Jump".into(), None),
                ("F2".into(), Some(tokens::TEXT_DIM)),
                ("Leaves the ground".into(), Some(tokens::TEXT_DIM)),
                ("In the air".into(), Some(tokens::TEXT_ACCENT)),
            ]
        );
    }

    #[test]
    fn a_menu_item_tooltip_leaves_out_what_the_item_shows() {
        let mut app = app();
        let control = app
            .world_mut()
            .spawn_scene(bsn! { Node @menu_item_tooltip() })
            .unwrap()
            .insert(RunOperation::new::<Jump>())
            .id();
        app.update();
        assert_eq!(
            texts(&mut app, control),
            [
                ("Leaves the ground".into(), Some(tokens::TEXT_DIM)),
                ("In the air".into(), Some(tokens::TEXT_ACCENT)),
            ]
        );
    }
}
