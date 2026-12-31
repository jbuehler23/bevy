use crate::{DynamicScene, DynamicSceneEntry};
use alloc::{string::String, vec::Vec};
use bevy_annotations::ReadOnly;
use bevy_ecs::{component::Component, reflect::ReflectComponent, resource::Resource};
use bevy_reflect::{std_traits::ReflectDefault, Reflect};

/// The environment variable that lets [`LaunchScenePlugin`](crate::LaunchScenePlugin) insert
/// [`RecordSceneOrigins`]. Any value that is not empty does.
pub const RECORD_SCENE_ORIGINS_VAR: &str = "BEVY_RECORD_SCENE_ORIGINS";

/// Gives each entity that is spawned from a `.bsn` file its [`SceneOrigin`].
///
/// Insert this before the [`ScenePlugin`](crate::ScenePlugin) is added.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordSceneOrigins;

/// The place in a `.bsn` file that an entity was spawned from. See [`RecordSceneOrigins`].
///
/// An entity that includes another file has the place that includes it. A clone of the entity has no origin.
///
/// This is only for the time the app runs. An app that saves its entities through reflection should
/// leave this component out.
#[derive(Component, Reflect, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[reflect(Component, Default, Clone, PartialEq, @ReadOnly)]
#[component(clone_behavior = Ignore)]
pub struct SceneOrigin {
    /// The asset path of the file.
    pub scene: String,
    /// The [`hash_scene_text`] of the file when it was loaded.
    pub text: u64,
    /// The number of the entity in the file. The root is 0. The others follow in the order they are written,
    /// each before its own related entities.
    pub index: u32,
    /// The [`hash_scene_text`] of the file that the entity includes, then of the file that one includes, and
    /// so on.
    pub included: Vec<u64>,
}

impl SceneOrigin {
    /// Replaces the origin that the entity has from the file it includes.
    pub(crate) fn replace(self, included: &mut Self) {
        let inner = core::mem::replace(included, self);
        if !inner.scene.is_empty() {
            included.included.push(inner.text);
            included.included.extend(inner.included);
        }
    }
}

/// A hash of the text of a scene that is the same in every app and on every platform.
pub fn hash_scene_text(text: &[u8]) -> u64 {
    text.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Adds the origin to each entity of the scene that was read from `text`.
pub(crate) fn record_origins(scene: &mut DynamicScene, path: &str, text: &[u8]) {
    fn record(scene: &mut DynamicScene, origin: &mut SceneOrigin) {
        let own = origin.clone();
        for entry in &mut scene.entries {
            let DynamicSceneEntry::Related(related) = entry else {
                continue;
            };
            for scene in &mut related.scenes {
                origin.index += 1;
                record(scene, origin);
            }
        }
        scene.entries.push(DynamicSceneEntry::Origin(own));
    }
    let mut origin = SceneOrigin {
        scene: path.into(),
        text: hash_scene_text(text),
        index: 0,
        included: Vec::new(),
    };
    record(scene, &mut origin);
}
