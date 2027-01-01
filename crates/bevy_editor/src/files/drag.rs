use alloc::{string::String, vec::Vec};

use bevy_ecs::{entity::EntityHashSet, message::MessageCursor, prelude::*};
use bevy_feathers::{
    constants::{fonts, size},
    display::caption,
    font_styles::InheritableFont,
    theme::{InheritableThemeTextColor, ThemeBackgroundColor, ThemeBorderColor},
    tokens,
};
use bevy_input::{
    keyboard::{KeyCode, KeyboardInput},
    ButtonState,
};
use bevy_inspector::{
    entity_tree::InspectorEntityRow,
    row_drag::{mark_row, EntityRowPlace},
    InspectorSource,
};
use bevy_log::warn;
use bevy_math::Vec2;
use bevy_operations::run::OperationsWorldExt;
use bevy_picking::{
    events::PointerDragStart,
    hover::HoverMap,
    pointer::{PointerAction, PointerButton, PointerId, PointerInput, PointerLocation},
};
use bevy_scene::prelude::*;
use bevy_scene_document::{open_scene, preview_of, scene_root, PreviewScene};
use bevy_text::{FontSourceTemplate, FontWeight, LineBreak, TextLayout};
use bevy_transform::components::Transform;
use bevy_ui::{px, widget::Text, Display, FlexDirection, GlobalZIndex, Node, UiRect};
use bevy_ui_widgets::DragProxy;

use super::{
    fields::{drop_file, drop_problem, field_of, mark_field},
    listing::name_of,
    panel::FileTile,
    place::{
        camera_of, placing_problem, point_in_view, scene_or_new, transform_at, transform_in_preview,
    },
    FileTypes, PlaceFile, ProjectFiles,
};
use crate::{scene::active_scene, snap_on_ground, viewport::surfaces::SurfacePoint};

const LABEL_OFFSET: Vec2 = Vec2::new(14.0, 10.0);
/// The label is above panels and menus.
const LABEL_Z: i32 = 1000;

/// A file that is dragged out of the panel.
#[derive(Resource)]
pub(crate) struct FileDrag {
    path: String,
    pointer: PointerId,
    inputs: MessageCursor<PointerInput>,
    keys: MessageCursor<KeyboardInput>,
    label: Entity,
    /// The scene that [`problem`](Self::problem) is about.
    scene: Option<Entity>,
    problem: Option<String>,
    /// Why the file does not fit the field it is over.
    field_problem: Option<String>,
    target: Target,
    shown: Option<Shown>,
    marker: Option<Entity>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Target {
    #[default]
    None,
    /// A point of the world that is seen in a viewport.
    Point(SurfacePoint),
    /// The entity of a row of the entity tree.
    Row { row: Entity, entity: Entity },
    /// The node of a field that points to an asset.
    Field(Entity),
}

/// The model under the pointer. It is a scene of its own, whose preview is moved below that of the
/// open one.
struct Shown {
    scene: Entity,
    /// The entity of the preview, and the transform it was spawned with.
    own: Option<(Entity, Transform)>,
}

/// The second line of the label, which says why the file cannot be placed.
#[derive(Component, Clone, Debug, Default)]
pub(super) struct DragProblem;

pub(super) fn start_drag(
    drag: On<PointerDragStart>,
    tiles: Query<&FileTile>,
    current: Option<Res<FileDrag>>,
    mut commands: Commands,
) {
    let Ok(tile) = tiles.get(drag.entity) else {
        return;
    };
    if drag.button != PointerButton::Primary || current.is_some() {
        return;
    }
    let source = drag.original_event_target();
    let (path, pointer) = (tile.0.clone(), drag.pointer.id);
    commands.queue(move |world: &mut World| {
        let name = name_of(&path).into();
        let label = match world.spawn_scene(drag_label(name)) {
            Ok(mut label) => label
                .insert((
                    DragProxy {
                        pointer_id: pointer,
                        offset: LABEL_OFFSET,
                    },
                    ChildOf(source),
                ))
                .id(),
            Err(error) => {
                warn!("{path} cannot be dragged: {error}");
                return;
            }
        };
        let scene = active_scene(world);
        let problem = placing_problem(world, &path, scene);
        let keys = world.resource::<Messages<KeyboardInput>>();
        let drag = FileDrag {
            path,
            pointer,
            inputs: MessageCursor::default(),
            keys: keys.get_cursor_current(),
            label,
            scene,
            problem,
            field_problem: None,
            target: Target::None,
            shown: None,
            marker: None,
        };
        world.insert_resource(drag);
    });
}

fn drag_label(name: String) -> impl Scene {
    bsn! {
        Node {
            flex_direction: FlexDirection::Column,
            padding: UiRect::axes(px(8), px(4)),
            border: px(1),
        }
        GlobalZIndex(LABEL_Z)
        ThemeBackgroundColor(tokens::TAB_DRAG_PROXY_BG)
        ThemeBorderColor(tokens::TAB_DRAG_PROXY_BORDER)
        InheritableThemeTextColor(tokens::TAB_DRAG_PROXY_TEXT)
        InheritableFont {
            font: FontSourceTemplate::Families(fonts::SANS),
            font_size: size::MEDIUM_FONT,
            weight: FontWeight::NORMAL,
        }
        Children [
            @caption(name)
            TextLayout { linebreak: LineBreak::NoWrap }
            --
            DragProblem
            @caption("")
            TextLayout { linebreak: LineBreak::NoWrap }
            Node {
                display: Display::None,
            }
        ]
    }
}

/// Finds what the pointer is over, shows the file there, and places it when the button is released.
pub(super) fn follow_drag(world: &mut World) {
    let Some(mut drag) = world.remove_resource::<FileDrag>() else {
        return;
    };
    let inputs = world.resource::<Messages<PointerInput>>();
    let mut released = None;
    for input in drag.inputs.read(inputs) {
        if input.pointer_id == drag.pointer {
            released = match input.action {
                PointerAction::Release(PointerButton::Primary) => Some(true),
                PointerAction::Press(PointerButton::Primary) => None,
                PointerAction::Cancel => Some(false),
                _ => released,
            };
        }
    }
    let keys = world.resource::<Messages<KeyboardInput>>();
    let escaped = drag
        .keys
        .read(keys)
        .any(|key| key.key_code == KeyCode::Escape && key.state == ButtonState::Pressed);
    if escaped || released == Some(false) {
        drag.end(world);
        return;
    }

    let scene = active_scene(world);
    if drag.scene != scene || released.is_some() {
        drag.scene = scene;
        drag.problem = placing_problem(world, &drag.path, scene);
    }
    let target = drag.find_target(world);
    drag.set_target(world, target);
    if released.is_none() {
        world.insert_resource(drag);
        return;
    }
    let path = drag.path.clone();
    let mut problem = drag.problem.take();
    let args = PlaceFile::args(path.clone());
    let args = match drag.target {
        Target::None => {
            problem = None;
            None
        }
        Target::Field(node) => {
            problem = drag
                .field_problem
                .take()
                .or_else(|| drop_file(world, node, &path).err());
            None
        }
        _ if problem.is_some() => None,
        Target::Point(SurfacePoint { point, normal }) => scene_or_new(world).map(|scene| {
            let args = args.with("parent", scene).with("point", point);
            match normal {
                Some(normal) => args.with("normal", normal),
                None => args,
            }
        }),
        Target::Row { entity, .. } => Some(args.with("parent", entity)),
    };
    if let Some(args) = args
        && let Err(error) = world.run_operation_with::<PlaceFile>(args)
    {
        problem = Some(error.to_string());
    }
    drag.end(world);
    if let Some(problem) = problem {
        let mut files = world.resource_mut::<ProjectFiles>();
        files.refuse(&path, &problem);
    }
}

impl FileDrag {
    fn end(mut self, world: &mut World) {
        self.hide(world);
        self.unmark(world);
        if let Ok(label) = world.get_entity_mut(self.label) {
            label.despawn();
        }
    }

    fn hide(&mut self, world: &mut World) {
        if let Some(shown) = self.shown.take()
            && let Ok(scene) = world.get_entity_mut(shown.scene)
        {
            scene.despawn();
        }
    }

    fn unmark(&mut self, world: &mut World) {
        if let Some(marker) = self.marker.take()
            && let Ok(marker) = world.get_entity_mut(marker)
        {
            marker.despawn();
        }
    }

    fn find_target(&self, world: &mut World) -> Target {
        let hits = world.get_resource::<HoverMap>();
        let hits = hits.and_then(|map| map.get(&self.pointer));
        let hits = hits.into_iter().flat_map(|hits| hits.keys().copied());
        for hit in hits.collect::<Vec<_>>() {
            if let Some(field) = field_of(world, hit) {
                return Target::Field(field);
            }
            if let Some(camera) = camera_of(world, hit) {
                let location = world.get::<PointerLocation>(hit);
                let position = location.and_then(|location| location.location.as_ref());
                let Some(position) = position.map(|location| location.position) else {
                    continue;
                };
                let ignored = self.shown_entities(world);
                let point = point_in_view(world, camera, Some(position), ignored).map(|seen| {
                    SurfacePoint {
                        point: snap_on_ground(world, seen.point, true),
                        ..seen
                    }
                });
                return point.map(Target::Point).unwrap_or_default();
            }
            if let Some(target) = row_of(world, hit) {
                return target;
            }
        }
        Target::None
    }

    /// The entities of the preview of the shown model.
    fn shown_entities(&self, world: &World) -> EntityHashSet {
        let preview = self.shown.as_ref();
        let preview = preview.and_then(|shown| preview_of(world, shown.scene));
        let mut found = EntityHashSet::default();
        let mut waiting = preview.into_iter().collect::<Vec<_>>();
        while let Some(entity) = waiting.pop() {
            found.insert(entity);
            waiting.extend(world.get::<Children>(entity).into_iter().flatten());
        }
        found
    }

    fn set_target(&mut self, world: &mut World, target: Target) {
        let is_marked = matches!(target, Target::Row { .. } | Target::Field(_));
        if !is_marked || self.target != target {
            self.unmark(world);
        }
        self.target = target;
        self.field_problem = match target {
            Target::Field(node) => drop_problem(world, node, &self.path),
            _ => None,
        };
        match target {
            Target::Point(_) if self.problem.is_none() => self.show(world),
            _ => self.hide(world),
        }
        if let Target::Row { row, .. } = target
            && self.problem.is_none()
            && self.marker.is_none()
        {
            self.marker = mark_row(world, row, EntityRowPlace::Inside);
        }
        if let Target::Field(node) = target
            && self.field_problem.is_none()
            && self.marker.is_none()
        {
            self.marker = Some(mark_field(world, node));
        }

        let problem = match target {
            Target::None => None,
            Target::Field(_) => self.field_problem.as_deref(),
            _ => self.problem.as_deref(),
        };
        let label = world.get::<Children>(self.label);
        let mut lines = label.into_iter().flatten().copied();
        let line = lines.find(|line| world.get::<DragProblem>(*line).is_some());
        if let Some(line) = line
            && let Some(mut node) = world.get_mut::<Node>(line)
        {
            let display = problem.map_or(Display::None, |_| Display::Flex);
            if node.display != display {
                node.display = display;
            }
            if let Some(problem) = problem
                && let Some(mut text) = world.get_mut::<Text>(line)
                && text.0 != problem
            {
                text.0 = problem.into();
            }
        }
    }

    fn show(&mut self, world: &mut World) {
        if self.shown.is_some() {
            return;
        }
        let ty = world.resource::<FileTypes>().of(&self.path);
        let Some(text) = ty.and_then(|(_, ty)| ty.entity_text(&self.path)) else {
            return;
        };
        match open_scene(world, &text) {
            Ok(scene) => {
                world.entity_mut(scene).insert(PreviewScene);
                self.shown = Some(Shown { scene, own: None });
            }
            Err(error) => self.problem = Some(alloc::format!("{error}")),
        }
    }
}

fn row_of(world: &World, entity: Entity) -> Option<Target> {
    let mut row = entity;
    let inspected = loop {
        if let Some(inspected) = world.get::<InspectorEntityRow>(row) {
            break inspected;
        }
        row = world.get::<ChildOf>(row)?.parent();
    };
    let entity = inspected.inspected;
    let is_in_scene = inspected.source == InspectorSource::Local
        && scene_root(world, entity).is_some_and(|root| Some(root) == active_scene(world));
    is_in_scene.then_some(Target::Row { row, entity })
}

/// Puts the shown model below the preview of the open scene, at the point under the pointer.
pub(super) fn move_shown(world: &mut World) {
    let Some(mut drag) = world.remove_resource::<FileDrag>() else {
        return;
    };
    if let (Target::Point(point), Some(shown)) = (drag.target, &mut drag.shown)
        && let Some(preview) = preview_of(world, shown.scene)
    {
        let own = match shown.own {
            Some((entity, own)) if entity == preview => own,
            _ => world.get::<Transform>(preview).copied().unwrap_or_default(),
        };
        shown.own = Some((preview, own));
        let scene = active_scene(world);
        let parent = scene.and_then(|scene| preview_of(world, scene));
        let parent_transform =
            scene.map_or_else(Default::default, |scene| transform_in_preview(world, scene));
        if world.get::<ChildOf>(preview).map(ChildOf::parent) != parent {
            let mut preview = world.entity_mut(preview);
            match parent {
                Some(parent) => preview.insert(ChildOf(parent)),
                None => preview.remove::<ChildOf>(),
            };
        }
        if let Ok(transform) = transform_at(point, own, &parent_transform)
            && world.get::<Transform>(preview) != Some(&transform)
        {
            world.entity_mut(preview).insert(transform);
        }
    }
    world.insert_resource(drag);
}
