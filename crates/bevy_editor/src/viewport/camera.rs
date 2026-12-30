use bevy_camera::{visibility::RenderLayers, Camera};
use bevy_camera_controller::pan_orbit_camera::prelude::PanOrbitCamera;
use bevy_ecs::{
    change_detection::DetectChangesMut,
    component::Component,
    entity::Entity,
    message::MessageReader,
    query::With,
    resource::Resource,
    system::{Commands, Query, Res, ResMut},
};
use bevy_gizmos::transform_gizmo::TransformGizmoState;
use bevy_input::{
    mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseButton, MouseScrollUnit},
    ButtonInput,
};
use bevy_math::{DVec3, Vec2};
use bevy_picking::{
    hover::HoverMap,
    mesh_picking::ray_cast::{MeshRayCast, MeshRayCastSettings},
    pointer::{PointerAction, PointerButton, PointerId, PointerInput, PointerLocation},
};
use bevy_transform::components::GlobalTransform;

use super::{EditorViewport, EditorViewportCamera};

/// The pointer buttons that move the camera of an [`EditorViewport`]. The scroll wheel zooms.
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct EditorViewportControls {
    /// Turns the camera around the point under the pointer.
    pub orbit: PointerButton,
    /// Moves the camera sideways and up.
    pub pan: PointerButton,
    /// How far one line of the scroll wheel zooms.
    pub zoom_per_line: f32,
}

impl Default for EditorViewportControls {
    fn default() -> Self {
        Self {
            orbit: PointerButton::Secondary,
            pan: PointerButton::Middle,
            zoom_per_line: 150.0,
        }
    }
}

/// The button that moves an editor camera, while it is held.
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct CameraDrag(pub(crate) PointerButton);

pub(super) fn control_cameras(
    controls: Res<EditorViewportControls>,
    gizmo: Option<Res<TransformGizmoState>>,
    viewports: Query<(&PointerId, &PointerLocation), With<EditorViewport>>,
    mut cameras: Query<(
        Entity,
        &mut EditorViewportCamera,
        &mut PanOrbitCamera,
        &Camera,
        &GlobalTransform,
        &RenderLayers,
        Option<&CameraDrag>,
    )>,
    layers: Query<&RenderLayers>,
    mut inputs: MessageReader<PointerInput>,
    mut ray_cast: MeshRayCast,
    mut commands: Commands,
) {
    let inputs: Vec<&PointerInput> = inputs.read().collect();
    let gizmo_held = gizmo.is_some_and(|gizmo| gizmo.active);
    for (entity, mut viewport_camera, mut orbit, camera, transform, camera_layers, drag) in
        &mut cameras
    {
        let Ok((pointer, location)) = viewports.get(viewport_camera.viewport) else {
            continue;
        };
        let mut anchor = |position: Vec2| -> Option<DVec3> {
            let ray = camera.viewport_to_world(transform, position).ok()?;
            let seen = |entity: Entity| {
                camera_layers.intersects(layers.get(entity).unwrap_or(&RenderLayers::default()))
            };
            let settings = MeshRayCastSettings::default().with_filter(&seen);
            let (_, hit) = ray_cast.cast_ray(ray, &settings).first()?;
            let point = transform.affine().inverse().transform_point3(hit.point);
            Some(point.as_dvec3())
        };
        let mut held = drag.map(|drag| drag.0);
        let mut moved = Vec2::ZERO;
        let mut zoomed = 0.0;
        let mut position = location.location.as_ref().map(|location| location.position);
        for input in inputs.iter().filter(|input| input.pointer_id == *pointer) {
            position = Some(input.location.position);
            match input.action {
                PointerAction::Press(button) if held.is_none() && !gizmo_held => {
                    if button == controls.orbit {
                        orbit.start_orbit(anchor(input.location.position));
                    } else if button == controls.pan {
                        orbit.start_pan(anchor(input.location.position));
                    } else {
                        continue;
                    }
                    held = Some(button);
                    moved = Vec2::ZERO;
                }
                PointerAction::Release(button) if held == Some(button) => {
                    orbit.send_screenspace_input(core::mem::take(&mut moved));
                    orbit.end_move();
                    held = None;
                }
                PointerAction::Cancel => {
                    orbit.end_move();
                    held = None;
                }
                PointerAction::Move { delta } => moved += delta,
                PointerAction::Scroll { unit, y, .. } if !gizmo_held => {
                    zoomed += match unit {
                        MouseScrollUnit::Line => y * controls.zoom_per_line,
                        MouseScrollUnit::Pixel => y,
                    };
                }
                _ => {}
            }
        }
        if position.is_none() && held.is_some() {
            orbit.end_move();
            held = None;
        }
        if held.is_some() {
            orbit.send_screenspace_input(moved);
            orbit.send_zoom_input(zoomed);
        } else if zoomed != 0.0 {
            if !orbit.current_motion.is_zooming_only() {
                orbit.start_zoom(position.and_then(&mut anchor));
            }
            orbit.send_zoom_input(zoomed);
        } else if orbit.current_motion.is_zooming_only() {
            orbit.send_zoom_input(0.0);
            let window = orbit.smoothing.zoom * 2;
            if orbit
                .motion_inputs()
                .is_none_or(|inputs| inputs.zoom_velocity_abs(window) <= 0.0)
            {
                orbit.end_move();
            }
        }
        if (held.is_some() || zoomed != 0.0) && !viewport_camera.moved {
            viewport_camera.moved = true;
        }
        match held {
            Some(button) if drag.map(|drag| drag.0) != held => {
                commands.entity(entity).insert(CameraDrag(button));
            }
            None if drag.is_some() => {
                commands.entity(entity).remove::<CameraDrag>();
            }
            _ => {}
        }
    }
}

/// Hides the mouse from the app while it is over a viewport or was pressed on one.
pub(super) fn hide_pointer_from_app(
    viewports: Query<(), With<EditorViewport>>,
    pointers: Query<&PointerLocation, With<EditorViewport>>,
    hover_map: Option<Res<HoverMap>>,
    mouse: Option<ResMut<ButtonInput<MouseButton>>>,
    motion: Option<ResMut<AccumulatedMouseMotion>>,
    scroll: Option<ResMut<AccumulatedMouseScroll>>,
) {
    let over = hover_map
        .as_ref()
        .and_then(|map| map.get(&PointerId::Mouse))
        .is_some_and(|hits| hits.keys().any(|entity| viewports.contains(*entity)));
    if over && let Some(mut mouse) = mouse {
        let pressed: Vec<MouseButton> = mouse.get_just_pressed().copied().collect();
        for button in pressed {
            mouse.reset(button);
        }
    }
    if over || pointers.iter().any(|pointer| pointer.location.is_some()) {
        if let Some(mut motion) = motion {
            motion.set_if_neq(AccumulatedMouseMotion::default());
        }
        if let Some(mut scroll) = scroll {
            scroll.set_if_neq(AccumulatedMouseScroll::default());
        }
    }
}
