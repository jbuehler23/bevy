---
title: Scenes that cannot be applied leave no related entities
pull_requests: []
---

If a scene cannot be applied, the entities that were already spawned for it are now despawned. An entity that the scene was applied to remains, with the components that were already added to it. Relationships from that entity to the despawned entities are removed.
