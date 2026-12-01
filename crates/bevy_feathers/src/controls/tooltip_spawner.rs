use alloc::sync::Arc;

use bevy_app::{App, Plugin, PostUpdate};
use bevy_ecs::{
    component::Component,
    entity::Entity,
    lifecycle::RemovedComponents,
    observer::On,
    query::{Changed, With},
    schedule::IntoScheduleConfigs,
    system::{Commands, Query},
};
use bevy_scene::{prelude::*, CommandsSceneExt};
use bevy_ui::{ComputedUiTargetCamera, UiSystems, UiTargetCamera};
use bevy_ui_widgets::{popover::PopoverAnchor, HideTooltip, ShowTooltip, Tooltip};

use crate::{controls::FeathersTooltip, display::caption};

/// Rich content for the tooltip of an entity with a [`Tooltip`]. Feathers shows this scene list in
/// place of the [`Tooltip`] text, which stays as the plain text version.
#[derive(Component, Clone)]
pub struct FeathersTooltipContent(pub Arc<dyn Fn() -> Box<dyn SceneList> + Send + Sync>);

impl FeathersTooltipContent {
    /// Content built by calling `scene` each time the tooltip is shown.
    pub fn new<S: SceneList>(scene: impl Fn() -> S + Send + Sync + 'static) -> Self {
        Self(Arc::new(move || Box::new(scene())))
    }
}

/// The entity whose [`Tooltip`] a spawned [`FeathersTooltip`] shows.
#[derive(Component, Clone, Copy, Debug)]
struct FeathersTooltipOwner(Entity);

type OwnerQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static Tooltip,
        Option<&'static FeathersTooltipContent>,
        Option<&'static ComputedUiTargetCamera>,
    ),
>;

fn spawn_popup(
    commands: &mut Commands,
    q_owner: &OwnerQuery,
    owner: Entity,
    anchor: PopoverAnchor,
) {
    let Ok((tooltip, content, camera)) = q_owner.get(owner) else {
        return;
    };
    let caption: Box<dyn SceneList> = match content {
        Some(content) => (content.0)(),
        None => {
            let text = tooltip.text.clone();
            Box::new(bsn_list! { @caption(text) })
        }
    };
    let side = tooltip.side;
    let mut popup = commands.spawn_scene(bsn! {
        @FeathersTooltip {
            @caption: {caption},
            @side: {side},
        }
    });
    popup.insert((anchor, FeathersTooltipOwner(owner)));
    if let Some(camera) = camera.and_then(ComputedUiTargetCamera::get) {
        popup.insert(UiTargetCamera(camera));
    }
}

fn spawn_feathers_tooltip(
    show: On<ShowTooltip>,
    q_owner: OwnerQuery,
    q_spawned: Query<Entity, With<FeathersTooltipOwner>>,
    mut commands: Commands,
) {
    for spawned in q_spawned.iter() {
        commands.entity(spawned).despawn();
    }
    spawn_popup(&mut commands, &q_owner, show.entity, show.anchor);
}

fn despawn_feathers_tooltip(
    hide: On<HideTooltip>,
    q_spawned: Query<(Entity, &FeathersTooltipOwner)>,
    mut commands: Commands,
) {
    for (spawned, owner) in q_spawned.iter() {
        if owner.0 == hide.entity {
            commands.entity(spawned).despawn();
        }
    }
}

fn refresh_changed_content(
    q_spawned: Query<(Entity, &FeathersTooltipOwner, &PopoverAnchor)>,
    q_changed: Query<(), Changed<FeathersTooltipContent>>,
    mut removed: RemovedComponents<FeathersTooltipContent>,
    q_owner: OwnerQuery,
    mut commands: Commands,
) {
    let removed: Vec<Entity> = removed.read().collect();
    for (spawned, owner, anchor) in q_spawned.iter() {
        if q_changed.contains(owner.0) || removed.contains(&owner.0) {
            commands.entity(spawned).despawn();
            spawn_popup(&mut commands, &q_owner, owner.0, *anchor);
        }
    }
}

/// Plugin that shows a [`FeathersTooltip`] for each [`Tooltip`] that the headless tooltip logic
/// decides to show.
pub struct FeathersTooltipPlugin;

impl Plugin for FeathersTooltipPlugin {
    fn build(&self, app: &mut App) {
        app.add_observer(spawn_feathers_tooltip)
            .add_observer(despawn_feathers_tooltip)
            .add_systems(
                PostUpdate,
                refresh_changed_content.before(UiSystems::Prepare),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{AssetApp, AssetPlugin};
    use bevy_ecs::hierarchy::Children;
    use bevy_scene::ScenePlugin;
    use bevy_ui::widget::Text;
    use bevy_ui_widgets::popover::PopoverAnchor;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((
            TaskPoolPlugin::default(),
            AssetPlugin::default(),
            ScenePlugin,
            FeathersTooltipPlugin,
        ));
        app.init_asset::<bevy_text::Font>();
        app
    }

    fn popups(app: &mut App) -> Vec<(Entity, PopoverAnchor)> {
        app.world_mut()
            .query_filtered::<(Entity, &PopoverAnchor), With<FeathersTooltip>>()
            .iter(app.world())
            .map(|(entity, anchor)| (entity, *anchor))
            .collect()
    }

    fn texts(app: &App, popup: Entity) -> Vec<String> {
        app.world()
            .get::<Children>(popup)
            .unwrap()
            .iter()
            .filter_map(|child| app.world().get::<Text>(*child))
            .map(|text| text.0.clone())
            .collect()
    }

    #[test]
    fn show_spawns_one_popup_and_hide_despawns_it() {
        let mut app = app();
        let first = app.world_mut().spawn(Tooltip::new("Cut")).id();
        let second = app.world_mut().spawn(Tooltip::new("Copy")).id();

        app.world_mut().trigger(ShowTooltip {
            entity: first,
            anchor: PopoverAnchor::Entity(first),
        });
        app.update();
        let shown = popups(&mut app);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, PopoverAnchor::Entity(first));
        assert_eq!(texts(&app, shown[0].0), vec!["Cut".to_string()]);

        app.world_mut().trigger(ShowTooltip {
            entity: second,
            anchor: PopoverAnchor::Entity(second),
        });
        app.update();
        let shown = popups(&mut app);
        assert_eq!(shown.len(), 1);
        assert_eq!(texts(&app, shown[0].0), vec!["Copy".to_string()]);

        app.world_mut().trigger(HideTooltip { entity: first });
        app.update();
        assert_eq!(popups(&mut app).len(), 1);
        app.world_mut().trigger(HideTooltip { entity: second });
        app.update();
        assert!(popups(&mut app).is_empty());
    }

    fn show(app: &mut App, owner: Entity) {
        app.world_mut().trigger(ShowTooltip {
            entity: owner,
            anchor: PopoverAnchor::Entity(owner),
        });
        app.update();
    }

    fn shown_texts(app: &mut App) -> Vec<String> {
        let shown = popups(app);
        assert_eq!(shown.len(), 1);
        texts(app, shown[0].0)
    }

    #[test]
    fn rich_content_replaces_the_text() {
        let mut app = app();
        let owner = app
            .world_mut()
            .spawn((
                Tooltip::new("Title. Body"),
                FeathersTooltipContent::new(|| {
                    bsn_list! {
                        Text("Title")
                        --
                        Text("Body")
                    }
                }),
            ))
            .id();
        show(&mut app, owner);
        assert_eq!(
            shown_texts(&mut app),
            vec!["Title".to_string(), "Body".to_string()]
        );
    }

    #[test]
    fn show_sent_again_after_a_text_change_replaces_the_popup() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Save")).id();
        show(&mut app, owner);
        app.world_mut().get_mut::<Tooltip>(owner).unwrap().text = "Saved".into();
        show(&mut app, owner);
        assert_eq!(shown_texts(&mut app), vec!["Saved".to_string()]);
    }

    #[test]
    fn popup_follows_rich_content_changes_while_shown() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Plain")).id();
        show(&mut app, owner);
        assert_eq!(shown_texts(&mut app), vec!["Plain".to_string()]);

        app.world_mut()
            .entity_mut(owner)
            .insert(FeathersTooltipContent::new(|| bsn_list! { Text("Rich") }));
        app.update();
        assert_eq!(shown_texts(&mut app), vec!["Rich".to_string()]);

        app.world_mut()
            .entity_mut(owner)
            .remove::<FeathersTooltipContent>();
        app.update();
        assert_eq!(shown_texts(&mut app), vec!["Plain".to_string()]);
    }

    #[test]
    fn hide_after_owner_despawn_removes_the_popup() {
        let mut app = app();
        let owner = app.world_mut().spawn(Tooltip::new("Cut")).id();
        app.world_mut().trigger(ShowTooltip {
            entity: owner,
            anchor: PopoverAnchor::Entity(owner),
        });
        app.update();
        app.world_mut().entity_mut(owner).despawn();
        app.world_mut().trigger(HideTooltip { entity: owner });
        app.update();
        assert!(popups(&mut app).is_empty());
    }
}
