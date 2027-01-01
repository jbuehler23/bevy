use crate::{BsnConverter, BsnLoaderError, UnresolvedEntries};
use bevy_app::App;
use bevy_asset::{io::Reader, Asset, AssetApp, AssetLoader, LoadContext};
use bevy_bsn::{
    parse_stream::ParseStream,
    span::Span,
    types::{BsnEntry, BsnRoot},
};
use bevy_ecs::reflect::AppTypeRegistry;
use bevy_reflect::{FromReflect, GetTypeRegistration, Reflect, TypePath};
use core::{any::TypeId, marker::PhantomData};
use tracing::warn;

/// An [`AssetLoader`] for files with a single asset of the type `A`, written as a BSN value such as
/// `StandardMaterial { perceptual_roughness: 0.9 }`. Fields that are not written have the values of the reflected
/// [`Default`].
///
/// The assets in the fields are dependencies of the asset. A file can have a value of another type that is registered to be
/// converted to `A`.
///
/// Add it with [`register_bsn_asset`](BsnAssetAppExt::register_bsn_asset).
#[derive(TypePath)]
pub struct BsnAssetLoader<A: Asset> {
    type_registry: AppTypeRegistry,
    unresolved_entries: UnresolvedEntries,
    extensions: &'static [&'static str],
    asset: PhantomData<fn() -> A>,
}

impl<A: Asset + Reflect> AssetLoader for BsnAssetLoader<A> {
    type Asset = A;
    type Settings = ();
    type Error = BsnLoaderError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _settings: &Self::Settings,
        load_context: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let text = str::from_utf8(&bytes)?;
        let root = ParseStream::from(Span::from(text)).parse::<BsnRoot>()?;
        let [entry] = &*root.0.entries else {
            return Err(BsnLoaderError::NotAnAsset);
        };
        let BsnEntry::FromTemplatePatch(value) = &entry.node else {
            return Err(BsnLoaderError::NotAnAsset);
        };

        let type_registry = self.type_registry.read();
        let path = load_context.path().clone();
        let mut on_unknown = |error| warn!("Left out a field in '{path}': {error}");
        let mut converter = BsnConverter::new(&type_registry, load_context);
        if self.unresolved_entries == UnresolvedEntries::LeaveOut {
            converter = converter.leave_out_unknown_fields(&mut on_unknown);
        }
        let asset = converter
            .convert_asset(value, TypeId::of::<A>())
            .map_err(|error| error.or_at(entry.location))?;
        let asset = asset.into_any().downcast::<A>();
        Ok(*asset.expect("the converter returns an asset of the type that is asked for"))
    }

    fn extensions(&self) -> &[&str] {
        self.extensions
    }
}

/// Extends [`App`] for assets that are written in BSN files of their own.
pub trait BsnAssetAppExt {
    /// Loads files with one of the `extensions` as assets of the type `A`, with a [`BsnAssetLoader`]. This registers the
    /// reflection of `A` too.
    ///
    /// Each extension is for one type of asset. Extensions with several parts are possible, and go before shorter ones: of
    /// `"bmat"` and `"water.bmat"`, the second is used for `lake.water.bmat`.
    fn register_bsn_asset<A>(&mut self, extensions: &'static [&'static str]) -> &mut Self
    where
        A: Asset + Reflect + FromReflect + GetTypeRegistration;
}

impl BsnAssetAppExt for App {
    fn register_bsn_asset<A>(&mut self, extensions: &'static [&'static str]) -> &mut Self
    where
        A: Asset + Reflect + FromReflect + GetTypeRegistration,
    {
        self.register_asset_reflect::<A>();
        let world = self.world();
        let unresolved_entries = world.get_resource::<UnresolvedEntries>();
        let loader = BsnAssetLoader::<A> {
            type_registry: world.resource::<AppTypeRegistry>().clone(),
            unresolved_entries: unresolved_entries.copied().unwrap_or_default(),
            extensions,
            asset: PhantomData,
        };
        self.register_asset_loader(loader)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy_app::TaskPoolPlugin;
    use bevy_asset::{
        io::{
            memory::{Dir, MemoryAssetReader},
            AssetSourceBuilder, AssetSourceId,
        },
        AssetPlugin, AssetServer, Assets, Handle, LoadState,
    };
    use bevy_reflect::prelude::*;
    use std::path::Path;

    #[derive(Asset, TypePath)]
    struct Picture;

    #[derive(Asset, Reflect, Clone, Debug, PartialEq)]
    #[reflect(Default)]
    struct Paint {
        roughness: f32,
        layers: u32,
        #[dependency]
        picture: Option<Handle<Picture>>,
    }

    impl Default for Paint {
        fn default() -> Self {
            Self {
                roughness: 0.5,
                layers: 1,
                picture: None,
            }
        }
    }

    #[derive(Reflect, Default)]
    #[reflect(Default)]
    struct Primer {
        layers: u32,
    }

    #[derive(Asset, Reflect, Default, Clone)]
    #[reflect(Default)]
    struct Water {
        depth: f32,
    }

    fn test_app(files: &[(&str, &str)], unresolved_entries: UnresolvedEntries) -> App {
        let root = Dir::default();
        for (path, text) in files {
            root.insert_asset_text(Path::new(path), text);
        }
        let mut app = App::new();
        app.insert_resource(unresolved_entries)
            .register_asset_source(
                AssetSourceId::Default,
                AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: root.clone() })),
            )
            .add_plugins((TaskPoolPlugin::default(), AssetPlugin::default()))
            .init_asset::<Picture>()
            .init_asset::<Paint>()
            .init_asset::<Water>()
            .register_bsn_asset::<Paint>(&["paint"])
            .register_bsn_asset::<Water>(&["water.paint"])
            .register_type::<Primer>()
            .register_type_conversion(|primer: Primer| {
                Ok::<_, Primer>(Paint {
                    layers: primer.layers,
                    ..Default::default()
                })
            });
        app
    }

    fn load<A: Asset>(app: &mut App, path: &'static str) -> Result<Handle<A>, String> {
        let handle = app.world().resource::<AssetServer>().load::<A>(path);
        for _ in 0..10_000 {
            app.update();
            match app.world().resource::<AssetServer>().load_state(&handle) {
                LoadState::Loaded => return Ok(handle),
                LoadState::Failed(error) => return Err(error.to_string()),
                _ => {}
            }
        }
        panic!("{path} was not loaded");
    }

    fn paint(text: &str) -> Result<Paint, String> {
        let mut app = test_app(&[("wall.paint", text)], UnresolvedEntries::Fail);
        let handle = load::<Paint>(&mut app, "wall.paint")?;
        let paints = app.world().resource::<Assets<Paint>>();
        Ok(paints.get(&handle).unwrap().clone())
    }

    #[test]
    fn a_file_has_the_fields_that_differ_from_the_default() {
        let loaded = paint("// Worn\nPaint { layers: 3 }").unwrap();
        let expected = Paint {
            layers: 3,
            ..Default::default()
        };
        assert_eq!(loaded, expected);
        assert_eq!(paint("Paint").unwrap(), Paint::default());
    }

    #[test]
    fn paths_in_a_file_are_dependencies() {
        let text = "Paint { picture: Some(\"stone.picture\") }";
        let loaded = paint(text).unwrap();
        let picture = loaded.picture.unwrap();
        assert_eq!(picture.path().unwrap().to_string(), "stone.picture");
    }

    #[test]
    fn a_value_of_another_type_is_converted() {
        assert_eq!(paint("Primer { layers: 4 }").unwrap().layers, 4);
    }

    #[test]
    fn a_file_without_a_single_asset_is_refused() {
        for text in ["", "#Name", "Paint Paint", "Paint Children [ Paint ]"] {
            let error = paint(text).unwrap_err();
            assert!(error.contains("a single asset"), "{text}: {error}");
        }
        let error = paint("Water { depth: 1.0 }").unwrap_err();
        assert!(error.contains("cannot become"), "{error}");
        let error = paint("Paint {\n    gloss: 1.0,\n}").unwrap_err();
        assert!(error.contains("no field `gloss`"), "{error}");
        assert!(error.contains("ine "), "{error}");
    }

    #[test]
    fn unknown_fields_can_be_left_out() {
        let files = [("wall.paint", "Paint { gloss: 1.0, layers: 2 }")];
        let mut app = test_app(&files, UnresolvedEntries::LeaveOut);
        let handle = load::<Paint>(&mut app, "wall.paint").unwrap();
        let paints = app.world().resource::<Assets<Paint>>();
        assert_eq!(paints.get(&handle).unwrap().layers, 2);
    }

    #[test]
    fn the_longer_extension_goes_first() {
        let files = [("lake.water.paint", "Water { depth: 2.0 }")];
        let mut app = test_app(&files, UnresolvedEntries::Fail);
        let handle = load::<Water>(&mut app, "lake.water.paint").unwrap();
        let waters = app.world().resource::<Assets<Water>>();
        assert_eq!(waters.get(&handle).unwrap().depth, 2.0);
    }
}
