### A `chase_camera` names its vehicle as the player once (#1667)
**Package.** vehicle
**What changed.** The chase camera used to write its vehicle into `PlayerView::player` on every frame it placed the eye. It now does so when the scene opens and when it starts to chase a vehicle, so a script's `set_player(id)` (the driver on foot) stands while the camera goes on chasing.
**What to do.** Nothing for a script. Rust that writes `PlayerView::player` in a scene with a chase camera now keeps what it wrote.
