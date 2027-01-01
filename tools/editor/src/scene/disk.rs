//! Notices when other programs change the files of open scenes.

use bevy::{
    editor::{
        is_document_unsaved,
        scene_document::{
            edit_scene, forget_scene_steps, mark_scene_saved, scene_root, update_scene_text,
            AssetDocument, SceneDocument, SceneEdit, SceneNode,
        },
        EditorDocument, EditorDocuments,
    },
    gizmos::transform_gizmo::TransformGizmoState,
    inspector::{InspectableEntity, InspectorSelection, InspectorSource},
    prelude::*,
    ui_widgets::ModalDialog,
};
use std::{
    fs, io,
    time::{Duration, Instant},
};

use super::{
    dialogs::ask_about_change,
    files::{asset_file, Stamp},
    not_a_scene, save_scene, show_problem, SceneFile,
};
use crate::{play::forget_played_scene, types::Problem};

const CHANGED: &str = "changed on disk";
const GONE: &str = "not on disk";

/// How often the files of open scenes are looked at.
#[derive(Resource)]
pub struct DiskCheckInterval(pub Duration);

impl Default for DiskCheckInterval {
    fn default() -> Self {
        Self(Duration::from_millis(500))
    }
}

/// What another program did to the file of a scene.
#[derive(Clone, Debug)]
pub struct DiskChange {
    /// The new content, or `None` if the file is gone.
    content: Option<Vec<u8>>,
    /// Whether the user was asked about it.
    is_asked: bool,
    /// Whether the content is not a scene.
    is_broken: bool,
}

impl DiskChange {
    /// Whether the file has other content, which saving would replace.
    pub fn has_content(&self) -> bool {
        self.content.is_some()
    }
}

/// Reads a scene without unsaved changes again when its file has changed, and asks about others once
/// their tab is active.
pub fn check_files(world: &mut World, mut last: Local<Option<Instant>>) {
    let interval = world.resource::<DiskCheckInterval>().0;
    if last.is_some_and(|last| last.elapsed() < interval) {
        return;
    }
    *last = Some(Instant::now());
    let mut scenes = world.query_filtered::<Entity, (With<SceneFile>, With<SceneDocument>)>();
    for scene in scenes.iter(world).collect::<Vec<_>>() {
        if look_at_file(world, scene, false).is_ok() {
            settle_change(world, scene);
        }
    }
}

/// Compares the file of `scene` with what it was read from or saved as. Unless `always` is set, a file
/// with the same time and size is not read.
pub fn look_at_file(world: &mut World, scene: Entity, always: bool) -> io::Result<()> {
    let Some(known) = world.get::<SceneFile>(scene) else {
        return Ok(());
    };
    let Ok((_, file)) = asset_file(world, &known.path) else {
        return Ok(());
    };
    let stamp = Stamp::of(&file);
    if !always && stamp == known.stamp && stamp.is_settled() {
        return Ok(());
    }
    let content = match fs::read(&file) {
        Ok(content) => Some(content),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let last = match &known.change {
        Some(change) => change.content.as_ref(),
        None => Some(&known.content),
    };
    let is_same = content.as_ref() == last;
    let mut known = world.get_mut::<SceneFile>(scene).unwrap();
    known.bypass_change_detection().stamp = stamp;
    if is_same {
        return Ok(());
    }
    let note = match &content {
        None => GONE,
        Some(content) if *content == known.content => "",
        Some(_) => CHANGED,
    };
    known.change = (!note.is_empty()).then_some(DiskChange {
        content,
        is_asked: false,
        is_broken: false,
    });
    set_note(world, scene, note);
    Ok(())
}

pub fn set_note(world: &mut World, scene: Entity, note: &str) {
    if let Some(mut document) = world.get_mut::<EditorDocument>(scene)
        && document.note != note
    {
        document.note = note.to_owned();
    }
}

fn settle_change(world: &mut World, scene: Entity) {
    let Some(file) = world.get::<SceneFile>(scene) else {
        return;
    };
    let Some(change) = file.change.as_ref().filter(|change| change.has_content()) else {
        return;
    };
    let (is_asked, is_broken) = (change.is_asked, change.is_broken);
    let gizmo = world.get_resource::<TransformGizmoState>();
    if gizmo.is_some_and(|gizmo| gizmo.active) {
        return;
    }
    if !is_document_unsaved(world, scene) {
        if !is_broken {
            reload_scene(world, scene);
            let is_read = world
                .get::<SceneFile>(scene)
                .is_some_and(|file| file.change.is_none());
            if is_read && world.get::<AssetDocument>(scene).is_some() {
                forget_scene_steps(world, scene);
            }
        }
        return;
    }
    let mut dialogs = world.query_filtered::<(), With<ModalDialog>>();
    let is_active = world.resource::<EditorDocuments>().active() == Some(scene);
    if is_active
        && !is_asked
        && dialogs.iter(world).next().is_none()
        && ask_about_change(world, scene, false).is_some()
        && let Some(change) = &mut world.get_mut::<SceneFile>(scene).unwrap().change
    {
        change.is_asked = true;
    }
}

/// Changes `scene` to the one its file has now, as a step that can be undone.
pub fn reload_scene(world: &mut World, scene: Entity) {
    let Some(file) = world.get::<SceneFile>(scene) else {
        return;
    };
    let path = file.path.clone();
    let change = file.change.as_ref();
    let Some(content) = change.and_then(|change| change.content.clone()) else {
        return;
    };
    let updated = str::from_utf8(&content)
        .map_err(|error| Problem::new(format!("{path} is not a scene"), error.to_string()))
        .and_then(|text| replace_scene(world, scene, &path, text, format!("Reload {path}")));
    let mut file = world.get_mut::<SceneFile>(scene).unwrap();
    match updated {
        Ok(()) => {
            file.content = content;
            file.change = None;
            mark_scene_saved(world, scene);
            set_note(world, scene, "");
            show_problem(world, &path, None);
        }
        Err(problem) => {
            if let Some(change) = &mut file.change {
                change.is_broken = true;
            }
            show_problem(world, &path, Some(problem));
        }
    }
}

/// Changes `scene` to the one in `text`, which comes from `path`, as a step called `label`. The entity with
/// the name of the selected one stays selected.
pub fn replace_scene(
    world: &mut World,
    scene: Entity,
    path: &str,
    text: &str,
    label: String,
) -> Result<(), Problem> {
    forget_played_scene(world, scene);
    let selected = world.resource::<InspectorSelection>().0.clone();
    let selected = selected
        .filter(|selected| selected.source == InspectorSource::Local)
        .map(|selected| selected.entity)
        .filter(|entity| scene_root(world, *entity) == Some(scene));
    let name = selected
        .and_then(|entity| world.get::<SceneNode>(entity)?.name())
        .map(ToOwned::to_owned);
    edit_scene(world, scene, SceneEdit::new(label), |world| {
        update_scene_text(world, scene, text).map_err(|error| not_a_scene(path, error))?;
        if let Some(selected) = selected
            && scene_root(world, selected).is_none()
        {
            let found = name.and_then(|name| find_named(world, scene, &name));
            let found = found.map(|entity| InspectableEntity::new(entity, InspectorSource::Local));
            world.resource_mut::<InspectorSelection>().0 = found;
        }
        Ok(())
    })
}

fn find_named(world: &World, root: Entity, name: &str) -> Option<Entity> {
    let mut open = vec![root];
    while let Some(entity) = open.pop() {
        if world.get::<SceneNode>(entity)?.name() == Some(name) {
            return Some(entity);
        }
        let children = world.get::<Children>(entity).into_iter().flatten();
        open.extend(children.filter(|child| world.get::<SceneNode>(**child).is_some()));
    }
    None
}

/// Lets the next save of `scene` replace what another program wrote, and saves it if `saves` is set.
pub fn keep_mine(world: &mut World, scene: Entity, saves: bool) {
    let Some(mut file) = world.get_mut::<SceneFile>(scene) else {
        return;
    };
    if let Some(content) = file.change.take().and_then(|change| change.content) {
        file.content = content;
    }
    set_note(world, scene, "");
    if saves {
        save_scene(world, scene);
    }
}

impl From<bevy::editor::scene_document::RefusedEdit> for Problem {
    fn from(refused: bevy::editor::scene_document::RefusedEdit) -> Self {
        Self::new("The scene cannot be saved".to_string(), refused.0)
    }
}
