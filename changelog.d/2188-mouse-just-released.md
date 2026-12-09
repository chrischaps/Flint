### `is_mouse_just_released(button)` for scripts (#2188)
**Package.** engine
**What changed.** A script can ask whether a mouse button came up this frame, beside `is_mouse_just_pressed`: `true` on the frame of the release and `false` on the next, for 0 left, 1 right and 2 middle. An input script's `up MouseLeft` reaches it as a real release does. Telling a click from a drag no longer needs a script to keep last frame's buttons itself.
**What to do.** Nothing. A script that kept its own copy of last frame's `is_mouse_pressed` to find a release can call `is_mouse_just_released` instead.
