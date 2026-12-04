//! A scene's buses, as the player will mix them (#2078): its
//! `[audio.buses]` laid over the project's, and each `audio_source.bus` held
//! to the buses that makes. A table the player refuses is a `bad-buses`
//! error with the key; a source on no bus is an `unknown-bus` warning, since
//! it still plays, on sfx. The scripts' bus names are the kernel's scripts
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
    for &id in world.entities_with_component(comp::AUDIO_SOURCE) {
        // A bus of the wrong type is the schema pass's
        let view = world.view(id, comp::AUDIO_SOURCE);
        let Some(bus) = view.raw("bus").and_then(|b| b.as_str()) else {
            continue;
        };
        if buses.get(bus).is_some() {
            continue;
        }
        let d = Diagnostic::warning(
            codes::UNKNOWN_BUS,
            format!(
                "no bus `{bus}` (the buses are {}), so it plays on sfx",
                names.join(", ")
            ),
        )
        .file(at.scene)
        .entity(world.get_name(id).unwrap_or_default())
        .component(comp::AUDIO_SOURCE)
        .field("bus")
        .hint(did_you_mean(bus, names.iter().copied()).unwrap_or_else(|| {
            format!("declare it as [audio.buses.{bus}], in flint.toml or in this scene")
        }));
        out.push(d);
    }
    out
}
