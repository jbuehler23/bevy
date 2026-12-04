use bevy_ecs::{
    entity::Entity,
    hierarchy::Children,
    observer::On,
    query::{Has, With},
    system::{Commands, Query, Res},
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    mouse::MouseScrollPixelsPerLine,
    ButtonInput, ButtonState,
};
use bevy_input_focus::FocusedInput;
use bevy_picking::{
    events::{
        PointerCancel, PointerClick, PointerDrag, PointerDragEnd, PointerDragStart, PointerScroll,
    },
    hover::Hovered,
    pointer::PointerButton,
};
use bevy_ui::{ComputedNode, ComputedUiRenderTargetInfo, UiGlobalTransform, UiScale};
use bevy_window::Window;

use super::{
    canvas::{fit_canvas, pointer_in_canvas, GraphCanvasState, GraphNodeCache, PanDrag},
    zoom_about, EdgeRouting, GraphCanvas, GraphCanvasLayers, GraphNode, GraphNodeUnselectable,
    GraphSelected, GraphView, GraphZoomLimits, HoveredEdge, InGraphCanvas, ZOOM_WHEEL_BASE,
};

fn space_held(keys: &Option<Res<ButtonInput<KeyCode>>>) -> bool {
    keys.as_ref()
        .is_some_and(|keys| keys.pressed(KeyCode::Space))
}

pub(crate) fn graph_on_drag_start(
    mut drag_start: On<PointerDragStart>,
    mut q_node: Query<(&GraphNode, &mut GraphNodeCache)>,
    mut q_canvas: Query<(&GraphView, &mut GraphCanvasState), With<GraphCanvas>>,
    keys: Option<Res<ButtonInput<KeyCode>>>,
) {
    let space = space_held(&keys);
    if let Ok((node, mut cache)) = q_node.get_mut(drag_start.entity) {
        if drag_start.button == PointerButton::Primary && !space {
            cache.drag_start = Some(node.position());
            drag_start.propagate(false);
        }
        return;
    }
    let Ok((view, mut state)) = q_canvas.get_mut(drag_start.entity) else {
        return;
    };
    let pans = drag_start.button == PointerButton::Middle
        || (drag_start.button == PointerButton::Primary && space);
    if pans {
        state.pan = Some(PanDrag {
            pointer: drag_start.pointer.id,
            button: drag_start.button,
            start: view.pan,
        });
        drag_start.propagate(false);
    }
}

pub(crate) fn graph_on_drag(
    mut drag: On<PointerDrag>,
    mut q_node: Query<(&mut GraphNode, &GraphNodeCache, &InGraphCanvas)>,
    mut q_canvas: Query<(&mut GraphView, &GraphCanvasState), With<GraphCanvas>>,
    ui_scale: Res<UiScale>,
) {
    let distance = drag.distance / ui_scale.0;
    if let Ok((mut node, cache, member)) = q_node.get_mut(drag.entity) {
        let Some(start) = cache.drag_start else {
            return;
        };
        if drag.button != PointerButton::Primary {
            return;
        }
        drag.propagate(false);
        let Ok((view, _)) = q_canvas.get(member.canvas()) else {
            return;
        };
        let position = start + distance / view.zoom;
        if node.position() != position {
            node.x = position.x;
            node.y = position.y;
        }
        return;
    }
    let Ok((mut view, state)) = q_canvas.get_mut(drag.entity) else {
        return;
    };
    let Some(pan) = state.pan else {
        return;
    };
    if pan.button != drag.button || pan.pointer != drag.pointer.id {
        return;
    }
    drag.propagate(false);
    let target = pan.start + distance;
    if view.pan != target {
        view.pan = target;
    }
}

pub(crate) fn graph_on_drag_end(
    mut drag_end: On<PointerDragEnd>,
    mut q_node: Query<&mut GraphNodeCache>,
    mut q_canvas: Query<&mut GraphCanvasState, With<GraphCanvas>>,
) {
    if let Ok(mut cache) = q_node.get_mut(drag_end.entity) {
        if cache.drag_start.is_some() && drag_end.button == PointerButton::Primary {
            cache.drag_start = None;
            drag_end.propagate(false);
        }
        return;
    }
    if let Ok(mut state) = q_canvas.get_mut(drag_end.entity)
        && state
            .pan
            .is_some_and(|pan| pan.button == drag_end.button && pan.pointer == drag_end.pointer.id)
    {
        state.pan = None;
        drag_end.propagate(false);
    }
}

pub(crate) fn graph_on_cancel(
    cancel: On<PointerCancel>,
    mut q_node: Query<&mut GraphNodeCache>,
    mut q_canvas: Query<&mut GraphCanvasState, With<GraphCanvas>>,
) {
    if let Ok(mut cache) = q_node.get_mut(cancel.entity) {
        cache.drag_start = None;
    }
    if let Ok(mut state) = q_canvas.get_mut(cancel.entity)
        && state
            .pan
            .is_some_and(|pan| pan.pointer == cancel.pointer.id)
    {
        state.pan = None;
    }
}

/// Selects a clicked node, and clears the selection on a click on empty canvas.
///
/// The release that ends a pan selects nothing and clears nothing, and a click on an edge
/// leaves the selection alone.
pub(crate) fn graph_on_click(
    mut click: On<PointerClick>,
    q_node: Query<(&InGraphCanvas, Has<GraphNodeUnselectable>), With<GraphNode>>,
    q_canvas: Query<(&GraphCanvasState, &GraphCanvasLayers, &HoveredEdge), With<GraphCanvas>>,
    q_selected: Query<&GraphSelected>,
    mut commands: Commands,
) {
    if click.button != PointerButton::Primary {
        return;
    }
    if let Ok((member, unselectable)) = q_node.get(click.entity) {
        click.propagate(false);
        if unselectable {
            return;
        }
        let canvas = member.canvas();
        let Ok((state, ..)) = q_canvas.get(canvas) else {
            return;
        };
        let node = click.entity;
        if state.pan.is_none() && q_selected.get(canvas).map(|s| s.node) != Ok(node) {
            commands.entity(canvas).insert(GraphSelected { node });
        }
        return;
    }
    let canvas = click.entity;
    let Ok((state, layers, hovered)) = q_canvas.get(canvas) else {
        return;
    };
    let original = click.original_event_target();
    if original != canvas && original != layers.content() && original != layers.edges() {
        return;
    }
    click.propagate(false);
    if state.pan.is_none() && hovered.0.is_none() && q_selected.contains(canvas) {
        commands.entity(canvas).remove::<GraphSelected>();
    }
}

pub(crate) fn graph_on_scroll(
    mut scroll: On<PointerScroll>,
    mut q_canvas: Query<
        (
            &mut GraphView,
            &GraphZoomLimits,
            &ComputedNode,
            &UiGlobalTransform,
            &ComputedUiRenderTargetInfo,
        ),
        With<GraphCanvas>,
    >,
    ui_scale: Res<UiScale>,
    pixels_per_line: Option<Res<MouseScrollPixelsPerLine>>,
) {
    let Ok((mut view, limits, node, transform, target)) = q_canvas.get_mut(scroll.entity) else {
        return;
    };
    scroll.propagate(false);
    let ratio = pixels_per_line.map(|r| *r).unwrap_or_default();
    let notches = scroll.to_lines(&ratio).y;
    if notches == 0.0 {
        return;
    }
    let Some(cursor) =
        pointer_in_canvas(scroll.pointer.position, node, transform, target, ui_scale.0)
    else {
        return;
    };
    let zoomed = zoom_about(
        *view,
        cursor,
        view.zoom * bevy_math::ops::powf(ZOOM_WHEEL_BASE, notches),
        limits,
    );
    if *view != zoomed {
        *view = zoomed;
    }
}

/// Fits a canvas to its content when F is pressed over it.
///
/// The canvas takes F when the pointer is over it and either the canvas itself has input
/// focus or nothing does. While a text field or any other widget has focus, the key is theirs.
pub(crate) fn graph_on_key(
    key: On<FocusedInput<KeyboardInput>>,
    q_window: Query<(), With<Window>>,
    mut q_canvas: Query<
        (
            Entity,
            &mut GraphView,
            &Hovered,
            &ComputedNode,
            &GraphCanvasLayers,
            &GraphZoomLimits,
            &EdgeRouting,
        ),
        With<GraphCanvas>,
    >,
    q_children: Query<&Children>,
    q_card: Query<(&GraphNode, &ComputedNode)>,
) {
    let input = &key.input;
    if input.key_code != KeyCode::KeyF || input.state != ButtonState::Pressed || input.repeat {
        return;
    }
    let focused = key.original_event_target();
    if key.focused_entity != focused {
        return;
    }
    let to_window = q_window.contains(focused);
    for (canvas, mut view, hovered, node, layers, limits, routing) in &mut q_canvas {
        if !hovered.get() || (!to_window && canvas != focused) {
            continue;
        }
        if let Some((fitted, _)) =
            fit_canvas(layers, node, limits, routing.flow, &q_children, &q_card)
            && *view != fitted
        {
            *view = fitted;
        }
    }
}
