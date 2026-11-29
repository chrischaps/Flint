### A package's scene binder and ground reader are lent the world to write (#1825)
**Package.** engine
**What changed.** `flint_package::bind::BindCtx::world` and `GroundCtx::world` are `&mut FlintWorld`, and a ground reader is `fn(&mut GroundCtx) -> Option<SceneGround>` (was `&GroundCtx`), so a package can spawn what its component makes (the terrain's scatter) after the scene's entities and before the host loads models and builds physics. `flint_package::surfaces::Surfaces` gained `gone: Vec<EntityId>`: entities a mid-scene change despawned, whose bodies the physics package removes.
**What to do.** A game package that registers a `ground_reader` takes `&mut GroundCtx`; one that builds a `Surfaces` adds `gone: Vec::new()` (or `..Default::default()`). Nothing else.
