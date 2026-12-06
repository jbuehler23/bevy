use bevy_a11y::AccessibilityNode;
use bevy_ecs::{entity::Entity, world::World};
use bevy_feathers::{
    focus::FocusIndicator,
    theme::{ThemeBorderColor, ThemeTextColor},
    tokens,
};
use bevy_input_focus::Focusable;
use bevy_operations::{OperationsWorldExt, RunOperation};
use bevy_picking::{cursor::EntityCursor, hover::Hovered};
use bevy_text::{LineBreak, TextLayout};
use bevy_ui::{px, Node, UiRect, Val};
use bevy_ui_widgets::Button;
use bevy_window::SystemCursorIcon;

pub(crate) fn bind_value_link(world: &mut World, value: Entity, run: RunOperation) {
    if !world
        .is_operation_available_with(&run.id, run.args.clone())
        .unwrap_or(false)
    {
        return;
    }
    let mut value = world.entity_mut(value);
    if let Some(mut node) = value.get_mut::<Node>() {
        node.flex_grow = 0.0;
        node.flex_basis = Val::Auto;
        node.border = UiRect::bottom(px(1));
    }
    value.insert((
        run,
        Button,
        Hovered::default(),
        FocusIndicator,
        EntityCursor::System(SystemCursorIcon::Pointer),
        ThemeTextColor(tokens::TEXT_ACCENT),
        ThemeBorderColor(tokens::TEXT_ACCENT),
        TextLayout {
            linebreak: LineBreak::NoWrap,
            ..Default::default()
        },
    ));
}

pub(super) fn unbind_value_link(world: &mut World, value: Entity) {
    let mut value = world.entity_mut(value);
    if !value.contains::<RunOperation>() {
        return;
    }
    if let Some(mut node) = value.get_mut::<Node>() {
        node.flex_grow = 1.0;
        node.flex_basis = px(0);
        node.border = UiRect::ZERO;
    }
    value
        .remove::<(
            RunOperation,
            Button,
            AccessibilityNode,
            Focusable,
            Hovered,
            FocusIndicator,
            EntityCursor,
            ThemeBorderColor,
        )>()
        .insert(TextLayout {
            linebreak: LineBreak::AnyCharacter,
            ..Default::default()
        });
}
