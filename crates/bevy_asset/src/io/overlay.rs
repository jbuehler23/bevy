use crate::io::{AssetReader, AssetReaderError, ErasedAssetReader, PathStream, Reader};
use alloc::{boxed::Box, sync::Arc, vec::Vec};
use atomicow::CowArc;
use futures_lite::{stream, StreamExt};
use std::path::Path;

/// An [`AssetReader`] that looks for a file in one reader first, and in another one if it is not there.
pub struct OverlayAssetReader {
    overlay: Arc<dyn ErasedAssetReader>,
    base: Arc<dyn ErasedAssetReader>,
}

impl OverlayAssetReader {
    /// Creates a reader whose files come from `overlay`, and from `base` if they are not there.
    pub fn new(
        overlay: impl Into<Arc<dyn ErasedAssetReader>>,
        base: impl Into<Arc<dyn ErasedAssetReader>>,
    ) -> Self {
        Self {
            overlay: overlay.into(),
            base: base.into(),
        }
    }
}

impl AssetReader for OverlayAssetReader {
    async fn read<'a>(
        &'a self,
        path: CowArc<'a, Path>,
    ) -> Result<impl Reader + 'static, AssetReaderError> {
        match self.overlay.read(path.clone()).await {
            Err(AssetReaderError::NotFound(_)) => self.base.read(path).await,
            found => found,
        }
    }

    async fn read_meta<'a>(
        &'a self,
        path: CowArc<'a, Path>,
    ) -> Result<impl Reader + 'static, AssetReaderError> {
        match self.overlay.read_meta(path.clone()).await {
            Err(AssetReaderError::NotFound(_)) => self.base.read_meta(path).await,
            found => found,
        }
    }

    async fn read_directory<'a>(
        &'a self,
        path: &'a Path,
    ) -> Result<Box<PathStream>, AssetReaderError> {
        let entries = match self.overlay.read_directory(path).await {
            Ok(entries) => entries,
            Err(AssetReaderError::NotFound(_)) => return self.base.read_directory(path).await,
            Err(error) => return Err(error),
        };
        let mut entries: Vec<_> = entries.collect().await;
        match self.base.read_directory(path).await {
            Ok(mut others) => {
                while let Some(other) = others.next().await {
                    if !entries.contains(&other) {
                        entries.push(other);
                    }
                }
            }
            Err(AssetReaderError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
        Ok(Box::new(stream::iter(entries)))
    }

    async fn is_directory<'a>(&'a self, path: &'a Path) -> Result<bool, AssetReaderError> {
        match self.overlay.is_directory(path).await {
            Err(AssetReaderError::NotFound(_)) => self.base.is_directory(path).await,
            found => found,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{
        memory::{Dir, MemoryAssetReader},
        AssetSourceBuilder, AssetSourceBuilders, AssetSourceId,
    };
    use crate::processor::AssetProcessor;
    use alloc::{string::String, vec};
    use bevy_tasks::block_on;
    use std::path::PathBuf;

    fn files(files: &[(&str, &str)]) -> Arc<dyn ErasedAssetReader> {
        let root = Dir::default();
        for (path, text) in files {
            root.insert_asset_text(Path::new(path), text);
            root.insert_meta_text(Path::new(path), &alloc::format!("meta of {text}"));
        }
        Arc::new(MemoryAssetReader { root })
    }

    fn read(reader: &dyn ErasedAssetReader, path: &str) -> Result<String, AssetReaderError> {
        block_on(async {
            let mut bytes = Vec::new();
            let mut file = reader.read(CowArc::Borrowed(Path::new(path))).await?;
            file.read_to_end(&mut bytes).await?;
            Ok(String::from_utf8(bytes).unwrap())
        })
    }

    #[test]
    fn a_file_of_the_overlay_hides_the_one_below() {
        let overlay = files(&[("a.txt", "new a"), ("sub/c.txt", "c")]);
        let base = files(&[("a.txt", "a"), ("b.txt", "b"), ("sub/d.txt", "d")]);
        let reader = OverlayAssetReader::new(overlay, base);
        assert_eq!(read(&reader, "a.txt").unwrap(), "new a");
        assert_eq!(read(&reader, "b.txt").unwrap(), "b");
        assert_eq!(read(&reader, "sub/c.txt").unwrap(), "c");
        assert_eq!(read(&reader, "sub/d.txt").unwrap(), "d");
        assert!(matches!(
            read(&reader, "e.txt"),
            Err(AssetReaderError::NotFound(_))
        ));
        let meta = block_on(ErasedAssetReader::read_meta_bytes(
            &reader,
            Path::new("a.txt"),
        ));
        assert_eq!(meta.unwrap(), b"meta of new a");
    }

    #[test]
    fn a_folder_lists_the_files_of_both_once() {
        let overlay = files(&[("sub/a.txt", ""), ("sub/c.txt", ""), ("new/d.txt", "")]);
        let base = files(&[("sub/a.txt", ""), ("sub/b.txt", ""), ("old/e.txt", "")]);
        let reader = OverlayAssetReader::new(overlay, base);
        let list = |path: &str| {
            let mut entries: Vec<PathBuf> = block_on(async {
                let entries = ErasedAssetReader::read_directory(&reader, Path::new(path)).await;
                entries.unwrap().collect().await
            });
            entries.sort();
            entries
        };
        let paths = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        let all = paths(&["sub/a.txt", "sub/b.txt", "sub/c.txt"]);
        assert_eq!(list("sub"), all);
        assert_eq!(list("new"), paths(&["new/d.txt"]));
        assert_eq!(list("old"), paths(&["old/e.txt"]));
    }

    #[test]
    fn the_overlay_covers_a_default_source_that_is_added_later() {
        let mut builders = AssetSourceBuilders::default();
        let overlay = Dir::default();
        overlay.insert_asset_text(Path::new("a.txt"), "new a");
        builders.overlay_default_source(move || {
            Box::new(MemoryAssetReader {
                root: overlay.clone(),
            })
        });
        let base = Dir::default();
        base.insert_asset_text(Path::new("b.txt"), "b");
        builders.insert(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: base.clone() })),
        );
        let sources = builders.build_sources(false, false);
        let sources = builders.apply_default_overlay(sources);
        let source = sources.get(AssetSourceId::Default).unwrap();
        let texts = ["a.txt", "b.txt"].map(|path| read(source.reader(), path).unwrap());
        assert_eq!(texts.to_vec(), vec!["new a", "b"]);
    }

    #[test]
    fn an_asset_processor_does_not_read_the_overlay() {
        let mut builders = AssetSourceBuilders::default();
        let overlay = Dir::default();
        overlay.insert_asset_text(Path::new("a.txt"), "new a");
        builders.overlay_default_source(move || {
            Box::new(MemoryAssetReader {
                root: overlay.clone(),
            })
        });
        let base = Dir::default();
        base.insert_asset_text(Path::new("a.txt"), "a");
        let written = Dir::default();
        builders.insert(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(MemoryAssetReader { root: base.clone() }))
                .with_processed_reader(move || {
                    Box::new(MemoryAssetReader {
                        root: written.clone(),
                    })
                }),
        );
        let (_, sources) = AssetProcessor::new(&mut builders, false);
        let source = sources.get(AssetSourceId::Default).unwrap();
        assert_eq!(read(source.reader(), "a.txt").unwrap(), "a");
    }
}
