---
title: Included scenes are looked up when a scene is resolved
pull_requests: []
---

A scene that includes another scene (`bsn! { :"player.scene" }`) now keeps the resolved included scene. It was looked up again each time the scene was spawned.

- `ResolvedScene::include_cached` takes the resolved scene as a second argument. This is the value of `ScenePatch::resolved`.
- `ResolveContext::cached` was removed. The included scene belongs to the `ResolvedScene`.
- `ApplySceneError::UnresolvedCachedScene` was replaced by `ResolveSceneError::UnresolvedCachedScene`, and `ApplySceneError::MissingCachedScene` was removed. Resolving a scene now fails if an included scene is not resolved.
- If an included scene asset changes, scenes that were already resolved keep the old one until they are resolved again.
- `ErasedTemplate` has a new method, `component_type_id`. Types that implement `Template` have it already.

If a scene cannot be applied, the related entities that it already spawned are now despawned.
