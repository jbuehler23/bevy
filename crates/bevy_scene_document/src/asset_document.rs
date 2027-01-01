use crate::{
    asset_values::asset_value_arguments,
    mark_scene_saved,
    tree::{parse_scene, spawn_scene_entity},
    OpenSceneError, SceneDocument,
};
use alloc::{string::String, vec, vec::Vec};
use bevy_bsn::types::{
    Bsn, BsnEntry, BsnFields, BsnRoot, BsnType, BsnValue, Commented, Location, PathSegment,
};
use bevy_ecs::prelude::*;
use bevy_remote::schemas::dynamic::ASSET_VALUE;

/// On the root of an open document whose text is a single asset and not a scene, such as
/// `StandardMaterial { metallic: 1.0 }`. See [`open_asset`].
///
/// The root is edited as an entity with one component that holds the asset, as in
/// `MeshMaterial3d<StandardMaterial>(asset_value(StandardMaterial { metallic: 1.0 }))`. [`scene_text`](crate::scene_text)
/// and [`scene_bsn`](crate::scene_bsn) return the asset alone, and [`update_scene_text`](crate::update_scene_text) takes
/// it alone.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[component(immutable)]
pub struct AssetDocument {
    /// The path of the component, without the type of the asset between angle brackets.
    pub component: String,
}

impl AssetDocument {
    /// The type of the asset as it is written in `bsn`, the entries of the root.
    pub fn asset_type(bsn: &Bsn) -> Option<String> {
        let [entry] = &*bsn.entries else {
            return None;
        };
        Some(held_asset(&entry.node)?.path.to_type_path())
    }

    pub(crate) fn parse(&self, text: &str) -> Result<Commented<Bsn>, OpenSceneError> {
        let mut bsn = parse_scene(text)?;
        let refuse = |location: Option<Location>| {
            OpenSceneError {
            message: "a file with an asset has a single value in it, such as `StandardMaterial { metallic: 1.0 }`".into(),
            location: location.unwrap_or(Location { line: 1, column: 1 }),
        }
        };
        let location = bsn.entries.get(1).and_then(|entry| entry.location);
        let [entry] = &mut *bsn.entries else {
            return Err(refuse(location));
        };
        let BsnEntry::FromTemplatePatch(asset) = &entry.node else {
            return Err(refuse(entry.location));
        };
        let holder = PathSegment {
            generics: vec![asset.path.clone()],
            ..PathSegment::from(self.component.as_str())
        };
        let asset = BsnFields::UnnamedFields(vec![BsnValue::Type(asset.clone()).into()]);
        let asset = BsnType::new([ASSET_VALUE], asset);
        let asset = BsnFields::UnnamedFields(vec![BsnValue::Type(asset).into()]);
        entry.node = BsnEntry::FromTemplatePatch(BsnType::new(vec![holder], asset));
        Ok(bsn)
    }

    /// Replaces the component in `bsn` with the asset in it.
    pub(crate) fn unwrap(bsn: &mut Bsn) {
        for entry in &mut bsn.entries {
            if let Some(asset) = held_asset(&entry.node) {
                entry.node = BsnEntry::FromTemplatePatch(asset.clone());
            }
        }
    }
}

fn held_asset(entry: &BsnEntry) -> Option<&BsnType> {
    let BsnEntry::FromTemplatePatch(component) = entry else {
        return None;
    };
    let BsnFields::UnnamedFields(fields) = &component.fields else {
        return None;
    };
    let [BsnValue::Type(field)] = fields.iter().map(|field| &field.node).collect::<Vec<_>>()[..]
    else {
        return None;
    };
    match &asset_value_arguments(field)?.first()?.node {
        BsnValue::Type(asset) => Some(asset),
        _ => None,
    }
}

/// Opens `text`, which is a single asset, as an [`AssetDocument`] whose root has the component `component`. Returns the
/// root.
pub fn open_asset(
    world: &mut World,
    text: &str,
    component: impl Into<String>,
) -> Result<Entity, OpenSceneError> {
    let document = AssetDocument {
        component: component.into(),
    };
    let bsn = document.parse(text)?;
    let root = spawn_scene_entity(world, bsn);
    world.entity_mut(root).insert((SceneDocument, document));
    mark_scene_saved(world, root);
    Ok(root)
}

/// The text of the asset that is written in `entry`, as it is in a file of its own. Returns `None` if `entry` has no
/// `asset_value(..)` or cannot be printed.
pub fn asset_text(entry: &BsnEntry) -> Option<String> {
    let asset = held_asset(entry)?.clone();
    let bsn = Bsn {
        entries: vec![BsnEntry::FromTemplatePatch(asset).into()],
    };
    BsnRoot(bsn.into()).to_text().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scene_text, update_scene_text, SceneNode};

    const TEXT: &str = "// Worn\nPaint {\n    // Dull\n    roughness: 0.9,\n}\n";

    #[test]
    fn an_asset_is_edited_in_a_component_and_written_alone() {
        let mut world = World::new();
        let root = open_asset(&mut world, TEXT, "Painted").unwrap();
        let node = world.get::<SceneNode>(root).unwrap().0.clone();
        let asset_type = AssetDocument::asset_type(&node);
        assert_eq!(asset_type.as_deref(), Some("Paint"));
        let written = BsnRoot(node).to_text().unwrap();
        let written = written.split_whitespace().collect::<String>();
        assert!(written.contains("Painted<Paint>(asset_value(Paint{"));
        let text = |world: &World| scene_text(world, root).unwrap().unwrap();
        assert_eq!(text(&world).trim(), TEXT.trim());

        update_scene_text(&mut world, root, "paint::Water").unwrap();
        assert_eq!(text(&world).trim(), "paint::Water");
    }

    #[test]
    fn text_without_a_single_asset_is_refused() {
        let mut world = World::new();
        for text in ["", "#Name", "Paint\nPaint"] {
            let error = open_asset(&mut world, text, "Painted").unwrap_err();
            assert!(error.message.contains("single value"), "{text}");
        }
        let error = open_asset(&mut world, "Paint\nPaint", "Painted").unwrap_err();
        assert_eq!(error.location.line, 2);
    }

    #[test]
    fn the_asset_of_an_entry_becomes_the_text_of_a_file() {
        let scene = parse_scene("Painted<Paint>(asset_value(Paint { roughness: 0.9 }))").unwrap();
        let text = asset_text(&scene.entries[0].node).unwrap();
        assert_eq!(text.trim(), "Paint { roughness: 0.9 }");
        let scene = parse_scene("Painted<Paint>(\"wall.paint\")").unwrap();
        assert_eq!(asset_text(&scene.entries[0].node), None);
    }
}
