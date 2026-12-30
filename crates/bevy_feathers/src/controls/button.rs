use bevy_app::{Plugin, PostUpdate, PreUpdate};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::Children,
    lifecycle::RemovedComponents,
    query::{Added, Changed, Has, Or, With},
    reflect::ReflectComponent,
    schedule::{common_conditions::any_with_component, IntoScheduleConfigs},
    system::{Commands, Query},
};
use bevy_picking::{cursor::EntityCursor, hover::Hovered, PickingSystems};
use bevy_reflect::{prelude::ReflectDefault, Reflect};
use bevy_scene::prelude::*;
use bevy_text::{FontSourceTemplate, FontWeight};
use bevy_ui::{
    px, AlignItems, Display, FlexDirection, InteractionDisabled, JustifyContent, Node, Pressed,
    UiRect, UiSystems,
};
use bevy_ui_widgets::Button;

use crate::{
    constants::{fonts, size},
    focus::FocusIndicator,
    font_styles::InheritableFont,
    rounded_corners::RoundedCorners,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor},
    tokens,
};

/// Color variants for buttons. This also functions as a component used by the dynamic styling
/// system to identify which entities are buttons.
#[derive(Component, Default, Clone, Reflect, Debug, PartialEq, Eq)]
#[reflect(Component, Clone, Default)]
pub enum ButtonVariant {
    /// The standard button appearance
    #[default]
    Normal,
    /// A button with a more prominent color, this is used for "call to action" buttons,
    /// default buttons for dialog boxes, and so on.
    Primary,
    /// Don't display the button background unless hovering or pressed.
    Plain,
    /// A light background, for an icon that can be turned on or chosen and is not.
    Unselected,
}

impl ButtonVariant {
    /// Returns [`ButtonVariant::Primary`] if `selected` is true, and [`ButtonVariant::Normal`]
    /// otherwise. Useful for buttons which act as toggles or radio groups.
    pub fn selected(selected: bool) -> Self {
        if selected {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Normal
        }
    }

    /// Returns [`ButtonVariant::Primary`] if `on` is true, and [`ButtonVariant::Unselected`]
    /// otherwise. Useful for icon buttons which act as toggles or radio groups.
    pub fn toggled(on: bool) -> Self {
        if on {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Unselected
        }
    }
}

const BUTTON_RADIUS: f32 = 5.0;

/// A button widget.
///
/// This is spawnable by inheriting it as a "scene component" with optional [`FeathersButtonProps`].
///
/// # Emitted events
/// * [`bevy_ui_widgets::Activate`] when any of the following happens:
///     * the pointer is released while hovering over the button.
///     * the ENTER or SPACE key is pressed while the button has keyboard focus.
///
///  These events can be disabled by adding an [`bevy_ui::InteractionDisabled`] component to the entity
#[derive(SceneComponent, Default, Clone)]
#[scene(FeathersButtonProps)]
#[derive(Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersButton;

/// Props used to construct a [`FeathersButton`] scene.
pub struct FeathersButtonProps {
    /// Label for this button. This can contain multiple entities, which will be contained
    /// in a horizontal flexbox.
    pub caption: Box<dyn SceneList>,
    /// Color variant for the button.
    pub variant: ButtonVariant,
    /// Rounded corners options
    pub corners: RoundedCorners,
}

impl Default for FeathersButtonProps {
    fn default() -> Self {
        Self {
            caption: Box::new(bsn_list! {}),
            variant: ButtonVariant::default(),
            corners: Default::default(),
        }
    }
}

impl FeathersButton {
    fn scene(props: FeathersButtonProps) -> impl Scene {
        bsn! {
            Node {
                height: size::ROW_HEIGHT,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                padding: UiRect::horizontal(px(8)),
                border_radius: {props.corners.to_border_radius(BUTTON_RADIUS)},
            }
            Button
            props.variant
            Hovered
            EntityCursor::System(bevy_window::SystemCursorIcon::Pointer)
            FocusIndicator
            ThemeBackgroundColor(tokens::BUTTON_BG)
            InheritableThemeTextColor(tokens::BUTTON_TEXT)
            InheritableFont {
                font: FontSourceTemplate::Families(fonts::SANS),
                font_size: size::MEDIUM_FONT,
                weight: FontWeight::NORMAL,
            }
            Children [
                {props.caption}
            ]
        }
    }
}

/// Tool button scene function: a smaller button for embedding in panel headers.
///
/// This is spawnable by inheriting it as a "scene component" with optional [`FeathersButtonProps`].
///
/// # Emitted events
/// * [`bevy_ui_widgets::Activate`] when any of the following happens:
///     * the pointer is released while hovering over the button.
///     * the ENTER or SPACE key is pressed while the button has keyboard focus.
///
///  These events can be disabled by adding an [`bevy_ui::InteractionDisabled`] component to the entity
#[derive(SceneComponent, Default, Clone)]
#[scene(FeathersButtonProps)]
#[derive(Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersToolButton;

impl FeathersToolButton {
    fn scene(props: FeathersButtonProps) -> impl Scene {
        bsn! {
            @FeathersButton {
                @caption: {props.caption},
                @variant: {props.variant},
                @corners: {props.corners}
            }
            Node {
                padding: UiRect::horizontal(px(4)),
                min_width: size::ROW_HEIGHT,
            }
        }
    }
}

/// A square button for a single [`icon`](crate::display::icon), as tall as the controls in the header
/// of a pane.
///
/// This is spawnable by inheriting it as a "scene component" with optional [`FeathersButtonProps`].
///
/// # Emitted events
/// * [`bevy_ui_widgets::Activate`], like a [`FeathersButton`].
#[derive(SceneComponent, Default, Clone)]
#[scene(FeathersButtonProps)]
#[derive(Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersIconButton;

impl FeathersIconButton {
    fn scene(props: FeathersButtonProps) -> impl Scene {
        bsn! {
            @FeathersButton {
                @caption: {props.caption},
                @variant: {props.variant},
                @corners: {props.corners}
            }
            Node {
                width: size::ICON_BUTTON,
                height: size::ICON_BUTTON,
                padding: UiRect::ZERO,
                flex_shrink: 0.0,
            }
        }
    }
}

/// A row of buttons that look like one. Only the outer corners of the first and the last button that
/// are shown are rounded.
///
/// Its children are buttons, or menus with a button.
#[derive(SceneComponent, Default, Clone, Reflect)]
#[reflect(Component, Clone, Default)]
pub struct FeathersButtonGroup;

impl FeathersButtonGroup {
    fn scene() -> impl Scene {
        bsn! {
            Node {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                align_items: AlignItems::Center,
                column_gap: px(1),
                flex_shrink: 0.0,
            }
        }
    }
}

fn round_button_groups(
    groups: Query<&Children, With<FeathersButtonGroup>>,
    children: Query<&Children>,
    buttons: Query<(), With<ButtonVariant>>,
    mut nodes: Query<&mut Node>,
) {
    for group in &groups {
        let shown = group
            .iter()
            .copied()
            .filter(|part| {
                nodes
                    .get(*part)
                    .is_ok_and(|node| node.display != Display::None)
            })
            .collect::<Vec<_>>();
        for (index, part) in shown.iter().enumerate() {
            let corners = match (index == 0, index + 1 == shown.len()) {
                (true, true) => RoundedCorners::All,
                (true, false) => RoundedCorners::Left,
                (false, true) => RoundedCorners::Right,
                (false, false) => RoundedCorners::None,
            };
            let border_radius = corners.to_border_radius(BUTTON_RADIUS);
            let button = match buttons.contains(*part) {
                true => Some(*part),
                false => children
                    .get(*part)
                    .into_iter()
                    .flatten()
                    .copied()
                    .find(|child| buttons.contains(*child)),
            };
            if let Some(mut node) = button.and_then(|button| nodes.get_mut(button).ok())
                && node.border_radius != border_radius
            {
                node.border_radius = border_radius;
            }
        }
    }
}

fn update_button_styles(
    q_buttons: Query<
        (
            Entity,
            &ButtonVariant,
            Has<InteractionDisabled>,
            Has<Pressed>,
            &Hovered,
            &ThemeBackgroundColor,
            &InheritableThemeTextColor,
        ),
        Or<(
            Changed<Hovered>,
            Changed<ButtonVariant>,
            Added<Pressed>,
            Added<InteractionDisabled>,
        )>,
    >,
    mut commands: Commands,
) {
    for (button_ent, variant, disabled, pressed, hovered, bg_color, font_color) in q_buttons.iter()
    {
        set_button_styles(
            button_ent,
            variant,
            disabled,
            pressed,
            hovered.0,
            bg_color,
            font_color,
            &mut commands,
        );
    }
}

fn update_button_styles_remove(
    q_buttons: Query<(
        Entity,
        &ButtonVariant,
        Has<InteractionDisabled>,
        Has<Pressed>,
        &Hovered,
        &ThemeBackgroundColor,
        &InheritableThemeTextColor,
    )>,
    mut removed_disabled: RemovedComponents<InteractionDisabled>,
    mut removed_pressed: RemovedComponents<Pressed>,
    mut commands: Commands,
) {
    removed_disabled
        .read()
        .chain(removed_pressed.read())
        .for_each(|ent| {
            if let Ok((button_ent, variant, disabled, pressed, hovered, bg_color, font_color)) =
                q_buttons.get(ent)
            {
                set_button_styles(
                    button_ent,
                    variant,
                    disabled,
                    pressed,
                    hovered.0,
                    bg_color,
                    font_color,
                    &mut commands,
                );
            }
        });
}

fn set_button_styles(
    button_ent: Entity,
    variant: &ButtonVariant,
    disabled: bool,
    pressed: bool,
    hovered: bool,
    bg_color: &ThemeBackgroundColor,
    font_color: &InheritableThemeTextColor,
    commands: &mut Commands,
) {
    let bg_token = match (variant, disabled, pressed, hovered) {
        (ButtonVariant::Normal, true, _, _) => tokens::BUTTON_BG_DISABLED,
        (ButtonVariant::Normal, false, true, _) => tokens::BUTTON_BG_PRESSED,
        (ButtonVariant::Normal, false, false, true) => tokens::BUTTON_BG_HOVER,
        (ButtonVariant::Normal, false, false, false) => tokens::BUTTON_BG,
        (ButtonVariant::Primary, true, _, _) => tokens::BUTTON_PRIMARY_BG_DISABLED,
        (ButtonVariant::Primary, false, true, _) => tokens::BUTTON_PRIMARY_BG_PRESSED,
        (ButtonVariant::Primary, false, false, true) => tokens::BUTTON_PRIMARY_BG_HOVER,
        (ButtonVariant::Primary, false, false, false) => tokens::BUTTON_PRIMARY_BG,
        (ButtonVariant::Plain, true, _, _) => tokens::BUTTON_PLAIN_BG_DISABLED,
        (ButtonVariant::Plain, false, true, _) => tokens::BUTTON_PLAIN_BG_PRESSED,
        (ButtonVariant::Plain, false, false, true) => tokens::BUTTON_PLAIN_BG_HOVER,
        (ButtonVariant::Plain, false, false, false) => tokens::BUTTON_PLAIN_BG,
        (ButtonVariant::Unselected, true, _, _) => tokens::BUTTON_UNSELECTED_BG_DISABLED,
        (ButtonVariant::Unselected, false, true, _) => tokens::BUTTON_UNSELECTED_BG_PRESSED,
        (ButtonVariant::Unselected, false, false, true) => tokens::BUTTON_UNSELECTED_BG_HOVER,
        (ButtonVariant::Unselected, false, false, false) => tokens::BUTTON_UNSELECTED_BG,
    };

    let font_color_token = match (variant, disabled) {
        (ButtonVariant::Primary, true) => tokens::BUTTON_PRIMARY_TEXT_DISABLED,
        (ButtonVariant::Primary, false) => tokens::BUTTON_PRIMARY_TEXT,
        (_, true) => tokens::BUTTON_TEXT_DISABLED,
        (_, false) => tokens::BUTTON_TEXT,
    };

    let cursor_shape = match disabled {
        true => bevy_window::SystemCursorIcon::NotAllowed,
        false => bevy_window::SystemCursorIcon::Pointer,
    };

    // Change background color
    if bg_color.0 != bg_token {
        commands
            .entity(button_ent)
            .insert(ThemeBackgroundColor(bg_token));
    }

    // Change font color
    if font_color.0 != font_color_token {
        commands
            .entity(button_ent)
            .insert(InheritableThemeTextColor(font_color_token));
    }

    // Change cursor shape
    commands
        .entity(button_ent)
        .insert(EntityCursor::System(cursor_shape));
}

/// Plugin which registers the systems for updating the button styles.
pub struct ButtonPlugin;

impl Plugin for ButtonPlugin {
    fn build(&self, app: &mut bevy_app::App) {
        app.add_systems(
            PreUpdate,
            (update_button_styles, update_button_styles_remove).in_set(PickingSystems::Last),
        )
        .add_systems(
            PostUpdate,
            round_button_groups
                .run_if(any_with_component::<FeathersButtonGroup>)
                .before(UiSystems::Prepare),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::App;
    use bevy_ecs::hierarchy::ChildOf;

    #[test]
    fn only_the_outer_corners_of_a_group_are_rounded() {
        let mut app = App::new();
        app.add_plugins(ButtonPlugin);
        let world = app.world_mut();
        let group = world.spawn((FeathersButtonGroup, Node::default())).id();
        let hidden = Node {
            display: Display::None,
            ..Default::default()
        };
        world.spawn((ButtonVariant::Normal, hidden, ChildOf(group)));
        let mut button = |parent| {
            let button = (ButtonVariant::Normal, Node::default(), ChildOf(parent));
            world.spawn(button).id()
        };
        let first = button(group);
        let middle = button(group);
        let menu = world.spawn((Node::default(), ChildOf(group))).id();
        let last = world
            .spawn((ButtonVariant::Normal, Node::default(), ChildOf(menu)))
            .id();
        let corners = |app: &App| {
            [first, middle, last]
                .map(|button| app.world().get::<Node>(button).unwrap().border_radius)
        };
        app.update();
        let radius = |corners: RoundedCorners| corners.to_border_radius(BUTTON_RADIUS);
        assert_eq!(
            corners(&app),
            [
                radius(RoundedCorners::Left),
                radius(RoundedCorners::None),
                radius(RoundedCorners::Right)
            ]
        );

        app.world_mut().despawn(menu);
        app.world_mut().despawn(first);
        app.update();
        let node = app.world().get::<Node>(middle).unwrap();
        assert_eq!(node.border_radius, radius(RoundedCorners::All));
    }
}
