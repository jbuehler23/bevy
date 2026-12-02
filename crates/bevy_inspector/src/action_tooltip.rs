//! Tooltips of controls bound to editor actions, laid out with `bevy_feathers`.
//!
//! [`InspectorPlugin`](crate::InspectorPlugin) gives each entity with an [`ActionTooltip`] a
//! [`FeathersTooltipContent`] built by [`action_tooltip_content`]. A [`FeathersTooltipContent`]
//! the app put there itself is left alone.

use alloc::{boxed::Box, sync::Arc};

use bevy_ecs::{
    component::Component,
    entity::Entity,
    hierarchy::Children,
    lifecycle::RemovedComponents,
    query::Changed,
    system::{Commands, Query},
};
use bevy_editor_actions::ActionTooltip;
use bevy_feathers::{
    controls::FeathersTooltipContent,
    theme::{ThemeTextColor, ThemedText},
    tokens,
};
use bevy_scene::prelude::*;
use bevy_ui::{px, widget::Text, AlignSelf, FlexDirection, Node, UiRect, Val};
use bevy_ui_widgets::{popover::PopoverSide, Tooltip};

/// The content of a tooltip laid out from `tooltip`: the label, with the shortcut dimmed at the
/// trailing edge of its line, then the description dimmed and wrapped, then the reason in the
/// accent text color.
pub fn action_tooltip_content(tooltip: &ActionTooltip) -> impl SceneList + use<> {
    let label = tooltip.label.clone().map(|label| {
        bsn_list! {
            Text(label)
            ThemedText
        }
    });
    let shortcut = tooltip.shortcut.clone().map(|shortcut| {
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
    let first_line = (tooltip.label.is_some() || tooltip.shortcut.is_some()).then(|| {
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
    let description = tooltip.description.clone().map(|description| {
        bsn_list! {
            Text(description)
            ThemeTextColor(tokens::TEXT_DIM)
        }
    });
    let reason = tooltip.reason.clone().map(|reason| {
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

/// A [`Tooltip`] showing `parts` on `side`, with the [`ActionTooltip`] that lays it out, for a
/// control that is not bound to an action but is described the same way.
pub fn described_tooltip(parts: ActionTooltip, side: PopoverSide) -> (Tooltip, ActionTooltip) {
    (Tooltip::new(parts.text()).with_side(side), parts)
}

/// The content this module put on an entity, to tell it from content the app put there.
#[derive(Component)]
pub(crate) struct ContentFromAction(Arc<dyn Fn() -> Box<dyn SceneList> + Send + Sync>);

pub(crate) fn sync_action_tooltip_content(
    changed: Query<
        (
            Entity,
            &ActionTooltip,
            Option<&FeathersTooltipContent>,
            Option<&ContentFromAction>,
        ),
        Changed<ActionTooltip>,
    >,
    mut removed: RemovedComponents<ActionTooltip>,
    owned: Query<(&FeathersTooltipContent, &ContentFromAction)>,
    mut commands: Commands,
) {
    for (entity, tooltip, content, from_action) in &changed {
        let app_owned = match (content, from_action) {
            (Some(content), Some(from_action)) => !Arc::ptr_eq(&content.0, &from_action.0),
            (Some(_), None) => true,
            (None, _) => false,
        };
        if app_owned {
            continue;
        }
        let tooltip = tooltip.clone();
        let content = FeathersTooltipContent::new(move || action_tooltip_content(&tooltip));
        let from_action = ContentFromAction(content.0.clone());
        commands.entity(entity).try_insert((content, from_action));
    }
    for entity in removed.read() {
        let Ok((content, from_action)) = owned.get(entity) else {
            continue;
        };
        let mut entity = commands.entity(entity);
        if Arc::ptr_eq(&content.0, &from_action.0) {
            entity.try_remove::<FeathersTooltipContent>();
        }
        entity.try_remove::<ContentFromAction>();
    }
}

#[cfg(test)]
mod tests {
    use alloc::{string::String, vec::Vec};

    use bevy_app::{App, TaskPoolPlugin, Update};
    use bevy_asset::{AssetApp, AssetPlugin};
    use bevy_ecs::entity::Entity;
    use bevy_feathers::theme::ThemeToken;
    use bevy_scene::{ScenePlugin, WorldSceneExt};

    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ScenePlugin,
        ))
        .add_systems(Update, sync_action_tooltip_content);
        app.init_asset::<bevy_text::Font>();
        app
    }

    fn texts(app: &App, root: Entity) -> Vec<(String, Option<ThemeToken>)> {
        let world = app.world();
        let mut found = Vec::new();
        let mut stack = alloc::vec![root];
        while let Some(entity) = stack.pop() {
            if let Some(text) = world.get::<Text>(entity) {
                found.push((
                    text.0.clone(),
                    world
                        .get::<ThemeTextColor>(entity)
                        .map(|color| color.0.clone()),
                ));
            }
            if let Some(children) = world.get::<Children>(entity) {
                stack.extend(children.iter().rev());
            }
        }
        found
    }

    #[test]
    fn content_dims_the_description_and_shortcut_and_accents_the_reason() {
        let mut app = app();
        let tooltip = ActionTooltip {
            label: Some("Step".into()),
            description: Some("Runs one frame".into()),
            shortcut: Some("F10".into()),
            reason: Some("Time is not paused".into()),
        };
        let content = action_tooltip_content(&tooltip);
        let root = app
            .world_mut()
            .spawn_scene(bsn! { Node Children [ {content} ] })
            .unwrap()
            .id();
        assert_eq!(
            texts(&app, root),
            [
                ("Step".into(), None),
                ("F10".into(), Some(tokens::TEXT_DIM)),
                ("Runs one frame".into(), Some(tokens::TEXT_DIM)),
                ("Time is not paused".into(), Some(tokens::TEXT_ACCENT)),
            ]
        );
    }

    #[test]
    fn content_follows_the_parts_and_leaves_app_content_alone() {
        let mut app = app();
        let tooltip = ActionTooltip {
            label: Some("Save".into()),
            ..Default::default()
        };
        let ours = app.world_mut().spawn(tooltip.clone()).id();
        let mine = FeathersTooltipContent::new(|| bsn_list! { Text("Mine") });
        let theirs = app.world_mut().spawn((tooltip, mine.clone())).id();
        app.update();
        assert!(app.world().get::<FeathersTooltipContent>(ours).is_some());
        let kept = app.world().get::<FeathersTooltipContent>(theirs).unwrap();
        assert!(Arc::ptr_eq(&kept.0, &mine.0));

        app.world_mut().entity_mut(ours).remove::<ActionTooltip>();
        app.world_mut().entity_mut(theirs).remove::<ActionTooltip>();
        app.update();
        assert!(app.world().get::<FeathersTooltipContent>(ours).is_none());
        assert!(app.world().get::<FeathersTooltipContent>(theirs).is_some());
    }
}
