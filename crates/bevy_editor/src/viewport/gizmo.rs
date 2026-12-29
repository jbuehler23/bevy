use core::mem;

use alloc::vec::Vec;

use bevy_ecs::{
    entity::Entity,
    hierarchy::ChildOf,
    query::{Has, Or, With, Without},
    resource::Resource,
    system::{Commands, Query, Res, ResMut, SystemParam},
};
use bevy_gizmos::transform_gizmo::{
    TransformGizmoCamera, TransformGizmoFocus, TransformGizmoOverlayCamera, TransformGizmoRoot,
    TransformGizmoSettings, TransformGizmoState,
};
use bevy_inspector::{
    entity_tree::InspectorUi, InspectorSelection, InspectorSource, NoInspectorPick, StandIns,
};
use bevy_picking::pointer::PointerLocation;
use bevy_transform::components::{GlobalTransform, Transform};

use super::{camera::CameraDrag, EditorViewport, EditorViewportCamera};

/// How near the pointer has to be to a handle, in logical pixels.
const HANDLE_DISTANCE: f32 = 10.0;

/// The gizmo settings of the editor while no viewport is shown, and those of the app, together
/// with the entities the app had marked for the gizmo, while one is.
#[derive(Resource)]
pub(super) struct EditorGizmo {
    settings: TransformGizmoSettings,
    app_focus: Vec<Entity>,
    app_cameras: Vec<Entity>,
    shown: bool,
    /// The viewport camera that draws the handles.
    pub(super) camera: Option<Entity>,
}

impl Default for EditorGizmo {
    fn default() -> Self {
        Self {
            settings: TransformGizmoSettings {
                axis_hit_distance: HANDLE_DISTANCE,
                confine_cursor: false,
                ..Default::default()
            },
            app_focus: Vec::new(),
            app_cameras: Vec::new(),
            shown: false,
            camera: None,
        }
    }
}

#[derive(SystemParam)]
pub(super) struct ViewportGizmo<'w, 's> {
    settings: Option<ResMut<'w, TransformGizmoSettings>>,
    state: Option<ResMut<'w, TransformGizmoState>>,
    focus: Query<'w, 's, Entity, With<TransformGizmoFocus>>,
    cameras: Query<'w, 's, Entity, With<TransformGizmoCamera>>,
}

/// Puts the gizmo on the selected entity while a viewport is shown, and gives it back to the app
/// afterwards.
pub(super) fn sync_gizmo(
    mut editor: ResMut<EditorGizmo>,
    gizmo: ViewportGizmo,
    viewport_cameras: Query<(Entity, &EditorViewportCamera, Has<CameraDrag>)>,
    pointers: Query<&PointerLocation, With<EditorViewport>>,
    selection: Res<InspectorSelection>,
    stand_ins: StandIns,
    movable: Query<(), (With<Transform>, With<GlobalTransform>)>,
    inspector_ui: Query<(), With<InspectorUi>>,
    parents: Query<&ChildOf>,
    mut commands: Commands,
) {
    let (Some(mut settings), Some(mut state)) = (gizmo.settings, gizmo.state) else {
        return;
    };
    let shown = !viewport_cameras.is_empty();
    if shown != editor.shown {
        editor.shown = shown;
        mem::swap(&mut *settings, &mut editor.settings);
        *state = TransformGizmoState::default();
        if shown {
            editor.app_focus = gizmo.focus.iter().collect();
            editor.app_cameras = gizmo.cameras.iter().collect();
        } else {
            for entity in &gizmo.focus {
                commands.entity(entity).try_remove::<TransformGizmoFocus>();
            }
            for entity in mem::take(&mut editor.app_focus) {
                if let Ok(mut entity) = commands.get_entity(entity) {
                    entity.try_insert(TransformGizmoFocus);
                }
            }
            for entity in mem::take(&mut editor.app_cameras) {
                if let Ok(mut entity) = commands.get_entity(entity) {
                    entity.try_insert(TransformGizmoCamera);
                }
            }
            editor.camera = None;
        }
    }
    if !shown {
        return;
    }

    let busy = state.active || viewport_cameras.iter().any(|(.., dragged)| dragged);
    let current = editor
        .camera
        .filter(|camera| viewport_cameras.contains(*camera));
    let pointed = viewport_cameras.iter().find(|(_, camera, _)| {
        pointers
            .get(camera.viewport)
            .is_ok_and(|pointer| pointer.location.is_some())
    });
    let camera = match (current, pointed) {
        (Some(current), _) if busy => Some(current),
        (_, Some((pointed, ..))) => Some(pointed),
        (Some(current), None) => Some(current),
        (None, None) => viewport_cameras.iter().next().map(|(camera, ..)| camera),
    };
    editor.camera = camera;
    for marked in &gizmo.cameras {
        if Some(marked) != camera {
            commands.entity(marked).try_remove::<TransformGizmoCamera>();
        }
    }
    if let Some(camera) = camera
        && !gizmo.cameras.contains(camera)
    {
        commands.entity(camera).insert(TransformGizmoCamera);
    }

    let selected = selection
        .0
        .as_ref()
        .filter(|selection| selection.source == InspectorSource::Local)
        .map(|selection| stand_ins.in_app(selection.entity))
        .filter(|entity| {
            movable.contains(*entity)
                && !core::iter::once(*entity)
                    .chain(parents.iter_ancestors(*entity))
                    .any(|entity| inspector_ui.contains(entity))
        });
    for focused in &gizmo.focus {
        if Some(focused) != selected {
            commands.entity(focused).try_remove::<TransformGizmoFocus>();
        }
    }
    if let Some(selected) = selected
        && !gizmo.focus.contains(selected)
    {
        commands.entity(selected).insert(TransformGizmoFocus);
    }
}

/// Hides the handles and their camera from the inspector's lists.
pub(super) fn hide_gizmo_entities(
    entities: Query<
        Entity,
        (
            Or<(With<TransformGizmoRoot>, With<TransformGizmoOverlayCamera>)>,
            Without<InspectorUi>,
        ),
    >,
    mut commands: Commands,
) {
    for entity in &entities {
        commands.entity(entity).insert(InspectorUi);
    }
}

/// Keeps a press on a handle from selecting what is behind it.
pub(super) fn keep_handles_from_picking(
    state: Option<Res<TransformGizmoState>>,
    viewports: Query<(Entity, Has<NoInspectorPick>), With<EditorViewport>>,
    mut commands: Commands,
) {
    let on_handle = state.is_some_and(|state| state.active || state.hovered_axis.is_some());
    for (viewport, marked) in &viewports {
        if on_handle && !marked {
            commands.entity(viewport).insert(NoInspectorPick);
        } else if !on_handle && marked {
            commands.entity(viewport).remove::<NoInspectorPick>();
        }
    }
}
