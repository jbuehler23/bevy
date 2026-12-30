---
title: "`Camera3d` no longer requires `Exposure`"
pull_requests: []
---

A `Camera3d` no longer gets an `Exposure` component by itself. A camera without one uses the new `GlobalExposure` resource, which has the same default value as before.

Queries such as `Query<&mut Exposure, With<Camera3d>>` only find cameras that were spawned with an `Exposure`. Add the component to cameras whose exposure you change, or change `GlobalExposure` instead:

```rust
commands.spawn((Camera3d::default(), Exposure::default()));
```

`Exposure` is also no longer an opaque type for reflection. Its `ev100` field can be read and written like that of any other struct.
