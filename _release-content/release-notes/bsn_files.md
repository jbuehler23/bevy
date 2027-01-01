---
title: Scenes in `.bsn` files
authors: ["@cart", "@jbuehler23"]
pull_requests: []
---

A scene can now be stored in a `.bsn` file, in the syntax of the `bsn!` macro:

```text
// enemy.bsn
#Enemy
Health { max: 200 }
Sprite { image: "enemy.png" }
Children [
    Sword
    --
    :"shield.bsn"
]
```

The file is loaded as a `ScenePatch` asset, and is used by its path like any other scene:

```rust
commands.queue_spawn_scene(bsn! {
    :"enemy.bsn"
    Health { max: 300 }
});
```

A component can be used in a file if its type is registered and it reflects `Component` and `Default`:

```rust
#[derive(Component, Reflect, Default, Clone)]
#[reflect(Component, Default)]
struct Health {
    max: u32,
}
```

Types with generic arguments are written as in code. An asset can be written in place of its path with `asset_value`, if its type or a type that it can be converted from is registered:

```text
#Crate
Mesh3d(asset_value(Cuboid { half_size: Vec3 { x: 0.5, y: 0.5, z: 0.5 } }))
MeshMaterial3d<StandardMaterial>(asset_value(StandardMaterial { base_color_texture: "crate.png" }))
```

All entities that are spawned from the file share these assets.

When a file changes and asset hot-reloading is enabled, the file and all files that include it are loaded again.

If a file cannot be loaded, the error names the file, the line and the column, and the type or field that is wrong.
