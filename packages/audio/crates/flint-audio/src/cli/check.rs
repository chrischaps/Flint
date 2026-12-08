//! A scene's buses, as the player will mix them (#2078): its
//! `[audio.buses]` laid over the project's, and each `audio_source` and
//! `audio_trigger`'s `bus` and `send` held to the buses that makes (#2102).
//! A table the player refuses is a `bad-buses` error with the key; a bus or
//! a send that is no bus is an `unknown-bus` warning, since the sound still
//! plays, on sfx and unsent. The scripts' bus names are the kernel's scripts
//! pass's, against the same buses (`flint_package::sound::SoundPoint::buses`).

use crate::bus::MANIFEST_TABLE;
use crate::Buses;
use flint_core::components as comp;
use flint_core::diagnostic::{codes, did_you_mean};
use flint_core::Diagnostic;
use flint_package::cli::TableCheck;

/// The scene's `[audio.buses]`, and every `audio_source` that names a bus.
pub fn check(at: &TableCheck) -> Vec<Diagnostic> {
    // A manifest that doesn't read is the project's own line
    let Ok(project) = Buses::for_project(at.project) else {
        return Vec::new();
    };
    let buses = match project.scene_over(&at.file.scene_tables()) {
        Ok(own) => own.map_or(project, |own| own.all),
        Err((key, what)) => {
            let field = if key.is_empty() { "buses" } else { &key };
            return vec![Diagnostic::error(codes::BAD_BUSES, what)
                .file(at.scene)
                .table(MANIFEST_TABLE)
                .field(field)
                .hint("the scene plays with the project's buses until it reads")];
        }
    };
    let Some(world) = at.world else {
        return Vec::new();
    };
    let names: Vec<&str> = buses.names().collect();
    let mut out = Vec::new();
    for component in [comp::AUDIO_SOURCE, comp::AUDIO_TRIGGER] {
        for &id in world.entities_with_component(component) {
            let view = world.view(id, component);
            for field in ["bus", "send"] {
                // A name of the wrong type is the schema pass's
                let Some(bus) = view.raw(field).and_then(|b| b.as_str()) else {
                    continue;
                };
                if buses.get(bus).is_some() {
                    continue;
                }
                let then = if field == "bus" {
                    "so it plays on sfx"
                } else {
                    "so it plays unsent"
                };
                let d = Diagnostic::warning(
                    codes::UNKNOWN_BUS,
                    format!(
                        "no bus `{bus}` (the buses are {}), {then}",
                        names.join(", ")
                    ),
                )
                .file(at.scene)
                .entity(world.get_name(id).unwrap_or_default())
                .component(component)
                .field(field)
                .hint(did_you_mean(bus, names.iter().copied()).unwrap_or_else(|| {
                    format!("declare it as [audio.buses.{bus}], in flint.toml or in this scene")
                }));
                out.push(d);
            }
        }
    }
    out
}
