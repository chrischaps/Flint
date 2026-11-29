### `set_position` on a character holds: the first-person walker goes on from where a script put it (#1733)
**Package.** first-person
**What changed.** A script's `set_position` on the entity with a `character_controller` now moves its body too, so the next step walks and falls from the new place. Before, the controller's next step put the character back where its body was, so a teleport to a spawn point or checkpoint lasted one frame. A teleport also stops a fall: the character starts from rest where it lands.
**What to do.** Nothing. A script that worked round it (moving the character by walking it there) can call `set_position` instead.
