use alloc::vec::Vec;
use core::cmp::Reverse;

use bevy_app::{App, Plugin, PostUpdate};
use bevy_camera::{ClearColor, Exposure, GlobalExposure};
use bevy_ecs::{
    change_detection::{DetectChanges, DetectChangesMut, Tick},
    component::Mutable,
    prelude::*,
    system::SystemChangeTick,
};
use bevy_reflect::prelude::*;

use crate::{
    directional_light::validate_shadow_map_size, DirectionalLightShadowMap, GlobalAmbientLight,
    SimulationLightSystems,
};

/// What a scene looks like as a whole. Put it on the root entity of the scene.
///
/// Each value that is set takes the place of a resource while the entity exists, see
/// [`SceneSettingPlugin`]. A value that is `None` leaves the resource as the app has it.
///
/// Cameras can still have values of their own, with an [`Exposure`] or an
/// [`AmbientLight`](crate::AmbientLight) component or with
/// [`ClearColorConfig::Custom`](bevy_camera::ClearColorConfig::Custom).
#[derive(Component, Clone, Debug, Default, PartialEq, Reflect)]
#[reflect(Component, Default, Clone, Debug, PartialEq)]
pub struct SceneRenderSettings {
    /// The [`GlobalExposure`].
    pub exposure: Option<Exposure>,
    /// The [`ClearColor`].
    pub clear_color: Option<ClearColor>,
    /// The [`GlobalAmbientLight`].
    pub ambient_light: Option<GlobalAmbientLight>,
    /// The [`DirectionalLightShadowMap`]. Its size is rounded up to a power of two and is at most
    /// [`MAX_SHADOW_MAP_SIZE`](Self::MAX_SHADOW_MAP_SIZE).
    pub directional_light_shadow_map: Option<DirectionalLightShadowMap>,
}

impl SceneRenderSettings {
    /// The largest shadow map that a scene can ask for.
    pub const MAX_SHADOW_MAP_SIZE: usize = 8192;

    fn shadow_map(&self) -> Option<DirectionalLightShadowMap> {
        let size = self.directional_light_shadow_map.as_ref()?.size;
        Some(DirectionalLightShadowMap {
            size: size.min(Self::MAX_SHADOW_MAP_SIZE).next_power_of_two(),
        })
    }
}

/// Applies [`SceneRenderSettings`].
#[derive(Default)]
pub struct SceneRenderSettingsPlugin;

impl Plugin for SceneRenderSettingsPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            SceneSettingPlugin::new(|settings: &SceneRenderSettings| {
                settings.exposure.map(GlobalExposure)
            }),
            SceneSettingPlugin::new(|settings: &SceneRenderSettings| settings.clear_color.clone()),
            SceneSettingPlugin::new(|settings: &SceneRenderSettings| {
                settings.ambient_light.clone()
            }),
            SceneSettingPlugin::new(SceneRenderSettings::shadow_map),
        ))
        .configure_sets(
            PostUpdate,
            SceneSettingSystems
                .before(validate_shadow_map_size)
                .before(SimulationLightSystems::UpdateDirectionalLightCascades),
        );
    }
}

/// The systems of every [`SceneSettingPlugin`], in [`PostUpdate`].
#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SceneSettingSystems;

/// Lets the component `S` of a scene decide the value of the resource `R`.
///
/// While an entity has an `S` with a value for `R`, the resource has that value. Once there is none,
/// the resource gets back the value that the app gave it last.
///
/// If several entities have an `S`, only one of them counts, also for the values it does not set:
/// the one with the fewest ancestors, and of those the one that got it first. So a scene goes before
/// the scenes it includes, and a scene that is added to another one does not change it.
///
/// Components of several types can have a value for `R`. The same order then decides between those
/// that have one, and on the same entity the plugin that was added first goes first.
///
/// ```
/// # use bevy_app::App;
/// # use bevy_ecs::prelude::*;
/// # use bevy_light::SceneSettingPlugin;
/// #[derive(Resource, Clone, PartialEq)]
/// struct Gravity(f32);
///
/// #[derive(Component)]
/// struct ScenePhysics {
///     gravity: Option<f32>,
/// }
///
/// # let mut app = App::new();
/// app.add_plugins(SceneSettingPlugin::new(|physics: &ScenePhysics| {
///     physics.gravity.map(Gravity)
/// }));
/// ```
pub struct SceneSettingPlugin<S, R> {
    value: fn(&S) -> Option<R>,
}

impl<S, R> SceneSettingPlugin<S, R> {
    /// `value` reads the value for the resource from the component.
    pub fn new(value: fn(&S) -> Option<R>) -> Self {
        Self { value }
    }
}

impl<S, R> Plugin for SceneSettingPlugin<S, R>
where
    S: Component,
    R: Resource<Mutability = Mutable> + Clone + PartialEq,
{
    fn build(&self, app: &mut App) {
        let mut setting = app.world_mut().get_resource_or_init::<SceneSetting<R>>();
        let index = setting.offers.len();
        setting.offers.push(None);
        if index == 0 {
            app.allow_ambiguous_resource::<SceneSetting<R>>()
                .add_systems(
                    PostUpdate,
                    apply_scene_setting::<R>.in_set(SceneSettingSystems),
                );
        }
        let value = self.value;
        app.add_systems(
            PostUpdate,
            (move |scenes: Query<(Entity, Ref<S>)>,
                   parents: Query<&ChildOf>,
                   ticks: SystemChangeTick,
                   mut setting: ResMut<SceneSetting<R>>| {
                let scene = scenes
                    .iter()
                    .map(|(entity, settings)| {
                        let rank = SceneRank {
                            ancestors: parents.iter_ancestors(entity).count(),
                            added: settings.added(),
                            entity,
                        };
                        (rank, settings)
                    })
                    .min_by_key(|(rank, _)| rank.key(ticks.this_run()));
                setting.offers[index] = scene.and_then(|(rank, settings)| {
                    Some(Offer {
                        rank,
                        changed: settings.last_changed(),
                        value: value(&settings)?,
                    })
                });
            })
            .in_set(SceneSettingSystems)
            .before(apply_scene_setting::<R>),
        );
    }
}

/// What decides about a resource. There is an offer for each type of component.
#[derive(Resource)]
struct SceneSetting<R: Resource> {
    offers: Vec<Option<Offer<R>>>,
    replaced: Option<Replaced<R>>,
}

impl<R: Resource> Default for SceneSetting<R> {
    fn default() -> Self {
        Self {
            offers: Vec::new(),
            replaced: None,
        }
    }
}

struct Offer<R> {
    rank: SceneRank,
    /// When the component changed.
    changed: Tick,
    value: R,
}

struct SceneRank {
    ancestors: usize,
    added: Tick,
    entity: Entity,
}

impl SceneRank {
    fn key(&self, now: Tick) -> (usize, Reverse<u32>, Entity) {
        let age = now.get().wrapping_sub(self.added.get());
        (self.ancestors, Reverse(age), self.entity)
    }
}

struct Replaced<R> {
    /// The value of the app.
    own: R,
    /// The value that the scene gave the resource.
    given: R,
    /// When the resource changed last.
    written: Tick,
    /// The position of the offer with `given`, its entity and when its component changed.
    source: (usize, Entity, Tick),
}

fn apply_scene_setting<R>(
    ticks: SystemChangeTick,
    mut setting: ResMut<SceneSetting<R>>,
    resource: Option<ResMut<R>>,
) where
    R: Resource<Mutability = Mutable> + Clone + PartialEq,
{
    let Some(mut resource) = resource else {
        return;
    };
    let SceneSetting { offers, replaced } = &mut *setting;
    let offer = offers
        .iter()
        .enumerate()
        .filter_map(|(index, offer)| Some((index, offer.as_ref()?)))
        .min_by_key(|(_, offer)| offer.rank.key(ticks.this_run()))
        .map(|(index, offer)| ((index, offer.rank.entity, offer.changed), &offer.value));
    if let (Some(replaced), Some((source, _))) = (&*replaced, offer)
        && replaced.source == source
        && replaced.written == resource.last_changed()
    {
        return;
    }
    let own = match replaced.take() {
        Some(replaced)
            if replaced.written == resource.last_changed() || replaced.given == *resource =>
        {
            replaced.own
        }
        _ if offer.is_none() => return,
        _ => resource.clone(),
    };
    match offer {
        Some((source, given)) => {
            resource.set_if_neq(given.clone());
            *replaced = Some(Replaced {
                own,
                given: given.clone(),
                written: resource.last_changed(),
                source,
            });
        }
        None => *resource = own,
    }
}

#[cfg(test)]
mod tests {
    use bevy_color::Color;

    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(SceneRenderSettingsPlugin)
            .insert_resource(GlobalExposure(Exposure { ev100: 5.0 }))
            .insert_resource(ClearColor(Color::BLACK))
            .insert_resource(GlobalAmbientLight::NONE)
            .insert_resource(DirectionalLightShadowMap { size: 512 });
        app.update();
        app
    }

    fn exposure(ev100: f32) -> SceneRenderSettings {
        SceneRenderSettings {
            exposure: Some(Exposure { ev100 }),
            ..Default::default()
        }
    }

    fn shown(app: &mut App) -> (f32, Color, usize) {
        app.update();
        let world = app.world();
        (
            world.resource::<GlobalExposure>().ev100,
            world.resource::<ClearColor>().0,
            world.resource::<DirectionalLightShadowMap>().size,
        )
    }

    #[test]
    fn only_the_values_that_are_set_replace_those_of_the_app() {
        let mut app = app();
        let scene = app.world_mut().spawn(SceneRenderSettings::default()).id();
        assert_eq!(shown(&mut app), (5.0, Color::BLACK, 512));

        app.world_mut().entity_mut(scene).insert(exposure(12.0));
        assert_eq!(shown(&mut app), (12.0, Color::BLACK, 512));

        let mut settings = app
            .world_mut()
            .get_mut::<SceneRenderSettings>(scene)
            .unwrap();
        settings.exposure = None;
        settings.clear_color = Some(ClearColor(Color::WHITE));
        assert_eq!(shown(&mut app), (5.0, Color::WHITE, 512));
    }

    #[test]
    fn the_app_gets_its_values_back() {
        let mut app = app();
        let all = SceneRenderSettings {
            exposure: Some(Exposure { ev100: 1.0 }),
            clear_color: Some(ClearColor(Color::WHITE)),
            ambient_light: None,
            directional_light_shadow_map: Some(DirectionalLightShadowMap { size: 1024 }),
        };
        let scene = app.world_mut().spawn(all.clone()).id();
        assert_eq!(shown(&mut app), (1.0, Color::WHITE, 1024));
        app.world_mut()
            .entity_mut(scene)
            .remove::<SceneRenderSettings>();
        assert_eq!(shown(&mut app), (5.0, Color::BLACK, 512));

        app.world_mut().entity_mut(scene).insert(all);
        assert_eq!(shown(&mut app), (1.0, Color::WHITE, 1024));
        app.world_mut().despawn(scene);
        assert_eq!(shown(&mut app), (5.0, Color::BLACK, 512));
    }

    #[test]
    fn a_scene_replaces_the_whole_ambient_light_of_the_app() {
        let mut app = app();
        let ambient_light = GlobalAmbientLight {
            color: Color::srgb(0.5, 0.6, 1.0),
            brightness: 300.0,
            affects_lightmapped_meshes: false,
        };
        let scene = app
            .world_mut()
            .spawn(SceneRenderSettings {
                ambient_light: Some(ambient_light.clone()),
                ..Default::default()
            })
            .id();
        assert_eq!(shown(&mut app), (5.0, Color::BLACK, 512));
        assert_eq!(*app.world().resource::<GlobalAmbientLight>(), ambient_light);

        app.world_mut().despawn(scene);
        app.update();
        let ambient_light = app.world().resource::<GlobalAmbientLight>();
        assert_eq!(*ambient_light, GlobalAmbientLight::NONE);
    }

    #[test]
    fn a_change_of_the_app_shows_once_the_scene_is_gone() {
        let mut app = app();
        let scene = app.world_mut().spawn(exposure(1.0)).id();
        assert_eq!(shown(&mut app).0, 1.0);
        app.insert_resource(GlobalExposure(Exposure { ev100: 7.0 }));
        assert_eq!(shown(&mut app).0, 1.0);
        app.world_mut().despawn(scene);
        assert_eq!(shown(&mut app).0, 7.0);
    }

    #[test]
    fn a_scene_goes_before_those_it_includes_and_those_added_later() {
        let mut app = app();
        let root = app.world_mut().spawn_empty().id();
        let included = app.world_mut().spawn((exposure(1.0), ChildOf(root))).id();
        assert_eq!(shown(&mut app).0, 1.0);
        let second = app.world_mut().spawn(exposure(2.0)).id();
        assert_eq!(shown(&mut app).0, 2.0);
        app.world_mut().entity_mut(root).insert(exposure(3.0));
        assert_eq!(shown(&mut app).0, 2.0);

        app.world_mut().despawn(second);
        assert_eq!(shown(&mut app).0, 3.0);
        app.world_mut()
            .entity_mut(root)
            .insert(SceneRenderSettings::default());
        assert_eq!(shown(&mut app).0, 5.0);
        app.world_mut()
            .entity_mut(root)
            .remove::<SceneRenderSettings>();
        assert_eq!(shown(&mut app).0, 1.0);
        app.world_mut().despawn(included);
        assert_eq!(shown(&mut app).0, 5.0);
    }

    #[test]
    fn a_shadow_map_size_is_a_power_of_two_that_fits_on_a_device() {
        let mut app = app();
        let scene = app.world_mut().spawn_empty().id();
        for (size, expected) in [(0, 1), (1000, 1024), (usize::MAX, 8192)] {
            app.world_mut()
                .entity_mut(scene)
                .insert(SceneRenderSettings {
                    directional_light_shadow_map: Some(DirectionalLightShadowMap { size }),
                    ..Default::default()
                });
            assert_eq!(shown(&mut app).2, expected);
        }
    }

    #[test]
    fn a_resource_that_the_scene_does_not_change_is_not_marked_changed() {
        let mut app = app();
        app.world_mut().spawn(exposure(1.0));
        app.update();
        let changed = app.world().resource_ref::<GlobalExposure>().last_changed();
        app.update();
        app.update();
        let resource = app.world().resource_ref::<GlobalExposure>();
        assert_eq!(resource.last_changed(), changed);
    }

    #[test]
    fn a_value_that_is_not_equal_to_itself_does_not_replace_that_of_the_app() {
        let mut app = app();
        let scene = app.world_mut().spawn(exposure(f32::NAN)).id();
        assert!(shown(&mut app).0.is_nan());
        let changed = app.world().resource_ref::<GlobalExposure>().last_changed();
        app.update();
        let resource = app.world().resource_ref::<GlobalExposure>();
        assert_eq!(resource.last_changed(), changed);
        app.world_mut().despawn(scene);
        assert_eq!(shown(&mut app).0, 5.0);
    }

    #[test]
    fn components_of_several_types_can_decide_about_one_resource() {
        #[derive(Component)]
        struct Night(Option<f32>);

        let mut app = app();
        app.add_plugins(SceneSettingPlugin::new(|night: &Night| {
            Some(GlobalExposure(Exposure { ev100: night.0? }))
        }));
        let scene = app
            .world_mut()
            .spawn((SceneRenderSettings::default(), Night(Some(2.0))))
            .id();
        assert_eq!(shown(&mut app).0, 2.0);
        app.world_mut().entity_mut(scene).insert(exposure(3.0));
        assert_eq!(shown(&mut app).0, 3.0);
        let changed = app.world().resource_ref::<GlobalExposure>().last_changed();
        app.update();
        let resource = app.world().resource_ref::<GlobalExposure>();
        assert_eq!(resource.last_changed(), changed);

        app.world_mut()
            .entity_mut(scene)
            .remove::<SceneRenderSettings>();
        assert_eq!(shown(&mut app).0, 2.0);
        app.world_mut().entity_mut(scene).insert(Night(None));
        assert_eq!(shown(&mut app).0, 5.0);
        app.world_mut().entity_mut(scene).insert(Night(Some(2.0)));
        app.update();
        app.world_mut().despawn(scene);
        assert_eq!(shown(&mut app).0, 5.0);
    }
}
