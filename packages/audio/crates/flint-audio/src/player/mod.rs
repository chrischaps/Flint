//! The audio package's player part (#1619, ADR 0138): what a launcher
//! lists ([`PACKAGE`]). The kernel names none of it.
//!
//! - **The sound** ([`AudioSystem`]) is the run's resource, as the host's
//!   [`flint_package::sound::Sound`]: a host opens it through
//!   [`SoundPoint`] (with a device, or silent), and it lasts the run, its
//!   decoded sounds with it. Music and rhythm play on its engine
//!   ([`crate::engine::of_mut`]).
//! - **A scene's sound** is [`AudioSubsystem`], built for every scene: the
//!   scene's sounds load as it is built, and the frame is where the player
//!   ran it before the package was one:
//!
//! | when | what |
//! |---|---|
//! | the scene's build | the scene's own buses (#2078), the scene's sounds (each `audio_source`'s, then `audio/`), the listener, the trigger rules, the sources |
//! | `Stage::PreScripts` | where each source is in its sound, the latency, the playing handles and the account of script sounds (#2080, `account`), for the scripts |
//! | `Stage::Physics` | the listener to the eye a controller placed (`PlayerView::listener`), while the `audio` policy runs |
//! | `Stage::PostPhysics` | the listener to the script's camera, where no controller placed an eye |
//! | `Stage::Sound` | a late bundle's sounds, the decode queue, then (while the policy runs) the triggers from the frame's events and the sources |
//! | `Stage::Sync` | a script's master low-pass (`set_audio_lowpass`) |
//! | `script_command` | the sounds scripts play, stop and fade, and the buses they set |
//! | the scene's end | one-shots and script loops stop; the sources forget it; its own buses go |
//!
//! - **The `audio` script module** ([`module::AUDIO_MODULE`]) is on in
//!   every scene of a run with the package.
//! - **A game's extension** plays on it through [`audio`].
//! - **Seeing it** (#2076): the F3 Audio panel ([`panel`]), the `audio`
//!   debug view ([`view`]) and the exit report's `[sound]` lines, all of
//!   them reading the engine's account ([`crate::engine::account`]).

pub(crate) mod account;
pub mod extension;
pub mod loading;
pub mod module;
pub mod panel;
mod sound;
mod subsystem;
pub mod view;

use crate::AudioSystem;
use flint_core::components as comp;
use flint_package::sound::SoundPoint;
use flint_package::{Package, Registry, Resources, SceneCtx};

pub use extension::{audio, ExtensionAudio, SoundOptions};
pub use subsystem::AudioSubsystem;

/// The package's name, as its manifest gives it.
pub const PACKAGE_NAME: &str = "audio";

/// The name a game state's policy pauses the sound by: triggers, the
/// sources' update and the first-person listener.
pub const POLICY: &str = "audio";

/// The `audio` package (`packages/audio/package.toml`).
pub static PACKAGE: AudioPackage = AudioPackage;

pub struct AudioPackage;

impl Package for AudioPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its builder (every scene has one), its policy name, its line for a
    /// project that leaves it out, the `audio` module, the volume flags, how
    /// a host opens the sound, and its debug view and panel.
    fn register(&self, registry: &mut Registry) {
        registry
            .named_subsystem(POLICY, subsystem::for_scene)
            .policy(POLICY)
            .when_left_out(left_out)
            .every_scene_modules(&[&module::AUDIO_MODULE])
            .player_args::<VolumeArgs>()
            .debug_view(view::VIEW, view::DOES, view::draw)
            .insert_point(SoundPoint {
                open: sound::open,
                unlock: sound::unlock,
                page: sound::page,
                buses: |project, scene| {
                    let names = |b: &crate::Buses| b.names().map(str::to_string).collect();
                    let buses = crate::Buses::for_project(project).map_err(|e| e.to_string())?;
                    crate::doppler::for_project(project).map_err(|e| e.to_string())?;
                    let Some((file, tables)) = scene else {
                        return Ok(names(&buses));
                    };
                    let file = flint_core::project::shown(file);
                    match buses.with_scene(tables, &file) {
                        Ok(own) => Ok(names(own.as_ref().map_or(&buses, |own| &own.all))),
                        Err(e) => Err(e.to_string()),
                    }
                },
            });
        if let Some(panels) = registry.point_mut::<flint_package::panels::ScenePanels>() {
            panels.0.push((PACKAGE_NAME, panel::for_scene));
        }
    }
}

/// The player's flags for the run's volume (they were the kernel's
/// `PlayerArgs` until #1619; for the whole run since #2071).
#[derive(Debug, Clone, Default, clap::Args)]
pub struct VolumeArgs {
    /// Scales the music bus for the whole run (linear, 0.0 = muted, 1.0 = as
    /// the game sets it), under every volume the game's flint.toml or its
    /// scripts give it
    #[arg(long, default_value_t = 1.0)]
    pub music_volume: f64,

    /// Scales the SFX bus for the whole run (linear, 0.0 = muted, 1.0 = as
    /// the game sets it), under every volume the game's flint.toml or its
    /// scripts give it
    #[arg(long, default_value_t = 1.0)]
    pub sfx_volume: f64,

    /// Sends no sound to the speakers: the main track stays silent over
    /// every bus, whatever a script sets. Sounds still play, so the game
    /// runs as it would (`flint capture` doesn't pass it: a take's stepped
    /// run opens no device, and its `sound.wav` is the main track)
    #[arg(long)]
    pub mute: bool,
}

/// The run's sound, if a host opened one (the player, a playtest): the
/// audio package's [`AudioSystem`].
pub fn system_of(resources: &Resources) -> Option<&AudioSystem> {
    flint_package::sound::of(resources)?
        .as_any()
        .downcast_ref::<AudioSystem>()
}

/// [`system_of`], to change.
pub fn system_of_mut(resources: &mut Resources) -> Option<&mut AudioSystem> {
    flint_package::sound::of_mut(resources)?
        .as_any_mut()
        .downcast_mut::<AudioSystem>()
}

/// What a scene with sounds hears when the project's `[packages]` leaves
/// `audio` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let mut uses: Vec<&str> = [comp::AUDIO_SOURCE, comp::AUDIO_TRIGGER]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    if ctx.tables.contains_key(crate::bus::MANIFEST_TABLE) {
        uses.push("[audio]");
    }
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "stay silent")
}
