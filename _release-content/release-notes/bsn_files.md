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

When a file changes and asset hot-reloading is enabled, the file and all files that include it are loaded again.

If a file cannot be loaded, the error names the file, the line and the column, and the type or field that is wrong.
