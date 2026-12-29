---
title: "`SceneEffect::apply` is unsafe"
pull_requests: []
---

`SceneEffect::apply` is now an `unsafe fn`, because the `BundleWriter` must only be used with the `World` of the `TemplateContext`. Add `unsafe` to your implementations of `SceneEffect`.

The fields `insert_relationship` and `insert_relationship_target` of `RelatedResolvedScenes` are now private. Use `RelatedResolvedScenes::new` to create it.
