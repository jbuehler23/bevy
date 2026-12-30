//! Hides and locks entities of a scene in the views of the editor.

use alloc::{
    format,
    string::{String, ToString},
    vec::Vec,
};

use bevy_app::{App, PostUpdate};
use bevy_camera::visibility::{InheritedVisibility, Visibility, VisibilitySystems};
use bevy_ecs::{entity::EntityHashSet, prelude::*};
use bevy_inspector::{
    entity_tree::{HiddenEdit, HideInViewLabel, ENTITY_CONTEXT_MENU},
    is_marked, InspectorHidden, InspectorLocked,
};
use bevy_operations::{
    keys::{KeyBinding, KeyChord, OperationKeymapAppExt},
    menu::OperationContextMenuAppExt,
    prelude::*,
};
use bevy_platform::collections::HashMap;
use bevy_scene_document::{scene_root, SceneNode, ScenePreviews};

use super::{
    active_scene,
    operations::{
        label_of, no_target, placed_below, targets, whole_selection, with_target, ENTITY,
        NO_OPEN_SCENE, WITH_SELECTION_PARAM,
    },
};
use crate::{EditorMenuAppExt, EditorMenuEntry, EditorPlugin, ScenePaneMenus};

pub(super) fn add_marks(app: &mut App) {
    app.init_resource::<HiddenPreviews>()
        .insert_resource(HideInViewLabel(
            "Hide in the view. This is not saved in the scene".into(),
        ))
        .add_observer(mark_hidden)
        .add_systems(
            PostUpdate,
            (
                find_hidden_previews
                    .run_if(are_hidden_previews_changed)
                    .before(VisibilitySystems::VisibilityPropagate),
                hide_previews
                    .after(find_hidden_previews)
                    .after(VisibilitySystems::VisibilityPropagate)
                    .before(VisibilitySystems::CheckVisibility),
            ),
        )
        .register_operation::<HideEntity>()
        .register_operation::<ShowEntity>()
        .register_operation::<HideOthers>()
        .register_operation::<ShowAll>()
        .register_operation::<LockEntity>()
        .register_operation::<UnlockEntity>()
        .register_operation::<UnlockAll>();

    let key = KeyChord::character('h');
    for binding in [
        KeyBinding::of::<HideEntity>(key),
        KeyBinding::of::<HideOthers>(key.with_shift()),
        KeyBinding::of::<ShowAll>(key.with_alt()),
    ] {
        app.add_key_binding(binding.in_context(EditorPlugin::KEY_CONTEXT));
    }

    let entries = |args: fn() -> OperationArgs| {
        [
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<HideEntity>().with_args(args()),
            EditorMenuEntry::operation::<HideOthers>().with_args(args()),
            EditorMenuEntry::operation::<ShowAll>(),
            EditorMenuEntry::Separator,
            EditorMenuEntry::operation::<LockEntity>().with_args(args()),
            EditorMenuEntry::operation::<UnlockEntity>().with_args(args()),
            EditorMenuEntry::operation::<UnlockAll>(),
        ]
    };
    for entry in entries(OperationArgs::new) {
        app.add_scene_pane_menu_entry(ScenePaneMenus::ENTITY, entry);
    }
    for entry in entries(whole_selection) {
        app.add_context_menu_entry(ENTITY_CONTEXT_MENU, entry);
    }
}

/// Put on an entity to show what is [`InspectorHidden`] as well while it exists. The viewports keep
/// their last image until then.
#[derive(Component)]
pub(crate) struct ShowHidden;

/// The entities of the previews that the views leave out.
#[derive(Resource, Default, PartialEq)]
pub(crate) struct HiddenPreviews(pub(crate) EntityHashSet);

/// Whether [`HiddenPreviews`] may be other entities than in the last frame.
fn are_hidden_previews_changed(
    marked: Query<(), (With<InspectorHidden>, NewlyHidden)>,
    children: Query<Entity, Changed<Children>>,
    shown: Query<(), With<ShowHidden>>,
    hidden: Res<HiddenPreviews>,
    mut unmarked: RemovedComponents<InspectorHidden>,
    mut without_previews: RemovedComponents<ScenePreviews>,
    mut without_children: RemovedComponents<Children>,
    mut was_shown: Local<bool>,
) -> bool {
    let is_shown = !shown.is_empty();
    let is_hidden = |entity: Entity| hidden.0.contains(&entity);
    let removed = unmarked.read().count() + without_previews.read().count();
    let has_lost_children = without_children.read().any(is_hidden);
    without_children.clear();
    core::mem::replace(&mut *was_shown, is_shown) != is_shown
        || removed > 0
        || has_lost_children
        || !marked.is_empty()
        || (!hidden.0.is_empty() && children.iter().any(is_hidden))
}

type NewlyHidden = Or<(Added<InspectorHidden>, Changed<ScenePreviews>)>;

fn find_hidden_previews(
    marked: Query<&ScenePreviews, With<InspectorHidden>>,
    children: Query<&Children>,
    shown: Query<(), With<ShowHidden>>,
    mut visibilities: Query<&mut Visibility>,
    mut hidden: ResMut<HiddenPreviews>,
) {
    let mut found = EntityHashSet::default();
    if shown.is_empty() {
        for preview in marked.iter().flat_map(ScenePreviews::iter) {
            found.insert(preview);
            found.extend(children.iter_descendants(preview));
        }
    }
    for entity in hidden.0.difference(&found) {
        if let Ok(mut visibility) = visibilities.get_mut(*entity) {
            visibility.set_changed();
        }
    }
    hidden.set_if_neq(HiddenPreviews(found));
}

type ChangedVisibility = Changed<InheritedVisibility>;

pub(crate) fn hide_previews(
    hidden: Res<HiddenPreviews>,
    mut visibilities: ParamSet<(
        Query<&mut InheritedVisibility>,
        Query<(Entity, &mut InheritedVisibility), ChangedVisibility>,
    )>,
) {
    if hidden.is_changed() {
        for entity in &hidden.0 {
            if let Ok(mut visibility) = visibilities.p0().get_mut(*entity) {
                visibility.set_if_neq(InheritedVisibility::HIDDEN);
            }
        }
    } else if !hidden.0.is_empty() {
        for (entity, mut visibility) in &mut visibilities.p1() {
            if hidden.0.contains(&entity) {
                visibility.set_if_neq(InheritedVisibility::HIDDEN);
            }
        }
    }
}

fn mark_hidden(edit: On<HiddenEdit>, nodes: Query<(), With<SceneNode>>, mut commands: Commands) {
    if !nodes.contains(edit.entity) {
        return;
    }
    let mut entity = commands.entity(edit.entity);
    match edit.hidden {
        true => entity.insert(InspectorHidden),
        false => entity.remove::<InspectorHidden>(),
    };
}

/// The entities of a scene that are hidden or locked in the editor.
///
/// Each is written as its path below the root of the scene, such as `/Room/Lamp`. A number behind a
/// name, as in `/Room/Lamp:1`, says how many entities with the same name are in front of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneMarks {
    /// The entities with [`InspectorHidden`].
    pub hidden: Vec<String>,
    /// The entities with [`InspectorLocked`].
    pub locked: Vec<String>,
}

impl SceneMarks {
    /// The marks of the scene with the root `scene`.
    pub fn of(world: &World, scene: Entity) -> Self {
        let mut marks = Self::default();
        let marked = marked_in::<InspectorHidden>(world, scene)
            .into_iter()
            .chain(marked_in::<InspectorLocked>(world, scene));
        let passed = marked
            .flat_map(|entity| with_ancestors(world, entity))
            .collect::<EntityHashSet>();
        let mut open = Vec::from([(scene, String::new())]);
        while let Some((entity, path)) = open.pop() {
            let written = || match path.as_str() {
                "" => "/".to_string(),
                path => path.to_string(),
            };
            if world.get::<InspectorHidden>(entity).is_some() {
                marks.hidden.push(written());
            }
            if world.get::<InspectorLocked>(entity).is_some() {
                marks.locked.push(written());
            }
            let mut below = named_below(world, entity);
            below.retain(|(child, _)| passed.contains(child));
            let below = below.into_iter().rev();
            open.extend(below.map(|(child, name)| (child, format!("{path}/{name}"))));
        }
        marks
    }

    /// Hides and locks the entities of the scene with the root `scene` that are in this, and no others.
    pub fn apply(&self, world: &mut World, scene: Entity) {
        clear::<InspectorHidden>(world, scene);
        clear::<InspectorLocked>(world, scene);
        for entity in entities_at(world, scene, &self.hidden) {
            world.entity_mut(entity).insert(InspectorHidden);
        }
        for entity in entities_at(world, scene, &self.locked) {
            world.entity_mut(entity).insert(InspectorLocked);
        }
    }

    /// Whether no entity is hidden or locked.
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.locked.is_empty()
    }
}

pub(super) fn with_ancestors(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    core::iter::successors(Some(entity), |entity| {
        world.get::<ChildOf>(*entity).map(ChildOf::parent)
    })
}

/// The entities directly below `parent` with a text for each that no other one of them has.
fn named_below(world: &World, parent: Entity) -> Vec<(Entity, String)> {
    let mut known = HashMap::<&str, usize>::default();
    let mut named = Vec::new();
    for child in placed_below(world, parent) {
        let name = world.get::<SceneNode>(child).and_then(SceneNode::name);
        let name = name.filter(|name| !name.contains(['/', ':']));
        let name = name.unwrap_or_default();
        let count = known.entry(name).or_default();
        let text = match *count {
            0 if !name.is_empty() => name.to_string(),
            before => format!("{name}:{before}"),
        };
        *count += 1;
        named.push((child, text));
    }
    named
}

fn entities_at(world: &World, scene: Entity, paths: &[String]) -> Vec<Entity> {
    let find = |path: &String| {
        let mut names = path.split('/').filter(|name| !name.is_empty());
        names.try_fold(scene, |entity, name| {
            let mut below = named_below(world, entity).into_iter();
            below.find_map(|(child, text)| (text == name).then_some(child))
        })
    };
    paths.iter().filter_map(find).collect()
}

/// The entities of `scene` with the component `C`.
fn marked_in<C: Component>(world: &World, scene: Entity) -> Vec<Entity> {
    let entities = world.try_query_filtered::<Entity, (With<C>, With<SceneNode>)>();
    let Some(mut entities) = entities else {
        return Vec::new();
    };
    let mut entities = entities.iter(world).collect::<Vec<_>>();
    entities.retain(|entity| scene_root(world, *entity) == Some(scene));
    entities
}

fn clear<C: Component>(world: &mut World, scene: Entity) {
    for entity in marked_in::<C>(world, scene) {
        world.entity_mut(entity).remove::<C>();
    }
}

/// Why `entities` are protected from being changed in the views, if one of them, one above them or one
/// below them is locked.
pub(super) fn locked_problem(world: &World, entities: &[Entity]) -> Option<String> {
    let is_locked = |entity: &&Entity| is_marked::<InspectorLocked>(world, **entity);
    if let Some(entity) = entities.iter().find(is_locked) {
        return Some(format!("{} is locked", label_of(world, *entity)));
    }
    let root = scene_root(world, *entities.first()?)?;
    marked_in::<InspectorLocked>(world, root)
        .into_iter()
        .find(|locked| with_ancestors(world, *locked).any(|entity| entities.contains(&entity)))
        .map(|locked| format!("{} is locked", label_of(world, locked)))
}

fn mark<C: Component + Default>(world: &mut World, args: &OperationArgs) -> OperationOutcome {
    let entities = targets(world, args);
    if entities.is_empty() {
        return OperationOutcome::Canceled;
    }
    for entity in entities {
        world.entity_mut(entity).insert(C::default());
    }
    OperationOutcome::Finished
}

fn unmark<C: Component>(world: &mut World, args: &OperationArgs) -> OperationOutcome {
    for entity in targets(world, args) {
        world.entity_mut(entity).remove::<C>();
    }
    OperationOutcome::Finished
}

fn unmark_all<C: Component>(world: &mut World) -> OperationOutcome {
    let Some(scene) = active_scene(world) else {
        return OperationOutcome::Canceled;
    };
    clear::<C>(world, scene);
    OperationOutcome::Finished
}

fn with_marked_target<C: Component>() -> AvailabilitySystem {
    AvailabilitySystem::new(|InRef(args): InRef<OperationArgs>, world: &World| {
        let targets = targets(world, args);
        targets
            .iter()
            .any(|entity| world.get::<C>(*entity).is_some())
    })
}

/// `state` is what the mark `C` makes of an entity.
fn no_marked_target<C: Component>(state: &'static str) -> ReasonSystem {
    ReasonSystem::new(move |InRef(args): InRef<OperationArgs>, world: &World| {
        let Some(entity) = targets(world, args).first().copied() else {
            let reason = active_scene(world).map_or(NO_OPEN_SCENE, |_| "No entity is selected");
            return Some(reason.to_string());
        };
        let above = with_ancestors(world, entity).find(|entity| world.get::<C>(*entity).is_some());
        let label = label_of(world, entity);
        Some(match above {
            Some(above) => format!(
                "{label} is {state} with {}, which is above it",
                label_of(world, above)
            ),
            None => format!("{label} is not {state}"),
        })
    })
}

fn with_any_marked<C: Component>() -> AvailabilitySystem {
    AvailabilitySystem::new(|_: InRef<OperationArgs>, world: &World| {
        active_scene(world).is_some_and(|scene| !marked_in::<C>(world, scene).is_empty())
    })
}

fn none_marked(reason: &'static str) -> ReasonSystem {
    ReasonSystem::new(move |_: InRef<OperationArgs>, world: &World| {
        Some(
            active_scene(world)
                .map_or(NO_OPEN_SCENE, |_| reason)
                .to_string(),
        )
    })
}

macro_rules! mark_operation {
    (
        $(#[$doc:meta])* $name:ident, $id:literal, $label:literal, $description:literal,
        [$($param:expr),*], $run:expr, $run_if:expr, $reason:expr
    ) => {
        $(#[$doc])*
        pub struct $name;

        impl Operation for $name {
            const ID: &'static str = $id;
            const LABEL: &'static str = $label;
            const DESCRIPTION: &'static str = $description;
            const PARAMETERS: &'static [OperationParam] = &[$($param),*];

            fn system() -> OperationSystem {
                OperationSystem::new(|InRef(args): InRef<OperationArgs>, world: &mut World| {
                    let run: fn(&mut World, &OperationArgs) -> OperationOutcome = $run;
                    run(world, args)
                })
            }

            fn run_if() -> Option<AvailabilitySystem> {
                Some($run_if)
            }

            fn unavailable_reason() -> Option<ReasonSystem> {
                Some($reason)
            }
        }
    };
}

mark_operation!(
    /// Hides an entity of the scene with everything below it, or all that are selected, in the views of
    /// the editor. It adds [`InspectorHidden`], which is not written into the scene.
    HideEntity,
    "scene.entity.hide",
    "Hide",
    "Hides the selected entities in the editor. This is not saved in the scene",
    [ENTITY, WITH_SELECTION_PARAM],
    mark::<InspectorHidden>,
    with_target(),
    no_target()
);

mark_operation!(
    /// Shows what [`HideEntity`] has hidden.
    ShowEntity,
    "scene.entity.show",
    "Show",
    "Shows the selected entities again that are hidden in the editor",
    [ENTITY, WITH_SELECTION_PARAM],
    unmark::<InspectorHidden>,
    with_marked_target::<InspectorHidden>(),
    no_marked_target::<InspectorHidden>("hidden in the editor")
);

mark_operation!(
    /// Hides all entities of the scene but the selected ones, those above and those below them.
    HideOthers,
    "scene.entity.hide_others",
    "Hide Others",
    "Hides everything but the selected entities in the editor. This is not saved in the scene",
    [ENTITY, WITH_SELECTION_PARAM],
    hide_others,
    with_target(),
    no_target()
);

mark_operation!(
    /// Shows everything that is hidden in the editor.
    ShowAll,
    "scene.show_all",
    "Show All",
    "Shows everything that is hidden in the editor",
    [],
    |world, _| unmark_all::<InspectorHidden>(world),
    with_any_marked::<InspectorHidden>(),
    none_marked("Nothing is hidden in the editor")
);

mark_operation!(
    /// Locks an entity of the scene with everything below it, or all that are selected. It adds
    /// [`InspectorLocked`], which is not written into the scene.
    ///
    /// Locked entities are not selected, moved or deleted in the viewport. The entity tree still
    /// selects them, and their values can be changed.
    LockEntity,
    "scene.entity.lock",
    "Lock",
    "Keeps the selected entities from being picked, moved and deleted in the viewport",
    [ENTITY, WITH_SELECTION_PARAM],
    mark::<InspectorLocked>,
    with_target(),
    no_target()
);

mark_operation!(
    /// Unlocks what [`LockEntity`] has locked.
    UnlockEntity,
    "scene.entity.unlock",
    "Unlock",
    "Lets the selected entities be picked and moved in the viewport again",
    [ENTITY, WITH_SELECTION_PARAM],
    unmark::<InspectorLocked>,
    with_marked_target::<InspectorLocked>(),
    no_marked_target::<InspectorLocked>("locked")
);

mark_operation!(
    /// Unlocks everything in the scene.
    UnlockAll,
    "scene.unlock_all",
    "Unlock All",
    "Unlocks everything that is locked in the scene",
    [],
    |world, _| unmark_all::<InspectorLocked>(world),
    with_any_marked::<InspectorLocked>(),
    none_marked("Nothing is locked")
);

fn hide_others(world: &mut World, args: &OperationArgs) -> OperationOutcome {
    let shown = targets(world, args);
    let Some(scene) = shown.first().and_then(|entity| scene_root(world, *entity)) else {
        return OperationOutcome::Canceled;
    };
    clear::<InspectorHidden>(world, scene);
    let above = shown
        .iter()
        .flat_map(|entity| with_ancestors(world, *entity))
        .collect::<EntityHashSet>();
    let mut open = Vec::from([scene]);
    let mut others = Vec::new();
    while let Some(entity) = open.pop() {
        if !above.contains(&entity) {
            others.push(entity);
        } else if !shown.contains(&entity) {
            open.extend(placed_below(world, entity));
        }
    }
    for entity in others {
        world.entity_mut(entity).insert(InspectorHidden);
    }
    OperationOutcome::Finished
}
