//! #2071: the main track, heard on both mixers. `set_bus_volume("master",
//! v)` scales everything (a game's own buses too), a run's mute holds the
//! main track silent whatever a script sets, and `--music-volume` /
//! `--sfx-volume` scale their bus for the whole run, not only where it
//! starts. Each is rendered: kira here by hand, and the browser's worklet
//! mixer fed what the engine wrote down its link (the ducks' ear).

use super::duck::tests::both_mixers;
use super::test_mixers::{looping, Ear};
use super::AudioEngine;
use crate::bus::Bus;
use crate::remote::protocol::{Command, Reader, BUS_MAIN};
use crate::remote::Link;

/// A game's own bus straight under the main track, as Soundings has four.
const WORLD: &str = "[audio.buses.world]\n";

/// Loudness once the last change's tween is past.
fn settled(ear: &mut Ear) -> f32 {
    ear.loudness(8);
    ear.loudness(40)
}

/// A loop on `sfx`, `music` and `world` at once.
fn three_loops(e: &mut AudioEngine) {
    let world = e.bus("world").unwrap();
    e.play_keyed(1, "line", looping(Bus::SFX, 0.3)).unwrap();
    e.play_keyed(2, "line", looping(Bus::MUSIC, 0.3)).unwrap();
    e.play_keyed(3, "line", looping(world, 0.3)).unwrap();
}

#[test]
fn master_halves_everything_and_the_players_master_multiplies_it_on_both_mixers() {
    for (mut e, mut ear, mixer) in both_mixers(WORLD) {
        three_loops(&mut e);
        let full = settled(&mut ear);
        assert!(full > 0.1, "{mixer}: the three loops are heard: {full}");

        e.set_bus_volume_named("master", 0.5).unwrap();
        let half = settled(&mut ear);
        assert!(
            (half / full - 0.5).abs() < 0.01,
            "{mixer}: master 0.5 halves everything: {half} vs {full}"
        );
        assert_eq!(e.main_volume(), 0.5);

        // The player's one slider, times the game's
        e.set_user_bus_volume("master", 0.5).unwrap();
        let quarter = settled(&mut ear);
        assert!(
            (quarter / full - 0.25).abs() < 0.01,
            "{mixer}: 0.5 x 0.5: {quarter} vs {full}"
        );
        assert_eq!(e.user_bus_volume("master"), 0.5);

        eprintln!("[2071] {mixer}: RMS full {full:.4}, master 0.5 {half:.4}, and the player's 0.5 {quarter:.4}");

        e.set_user_bus_volume("master", 1.0).unwrap();
        e.set_bus_volume_named("master", 1.0).unwrap();
        let back = settled(&mut ear);
        assert!((back - full).abs() < 0.005, "{mixer}: back: {back}");
    }
}

#[test]
fn a_muted_run_is_silent_whatever_a_script_sets_on_both_mixers() {
    for (mut e, mut ear, mixer) in both_mixers(WORLD) {
        // As the player does at the first scene: before any sound
        e.set_muted(true);
        three_loops(&mut e);
        // What a game's script does when it fades its mix in
        e.set_bus_volume_named("music", 1.0).unwrap();
        e.set_bus_volume_named("world", 1.0).unwrap();
        e.set_bus_volume_named("master", 1.0).unwrap();
        e.set_user_bus_volume("master", 1.0).unwrap();
        let heard = settled(&mut ear);
        assert_eq!(heard, 0.0, "{mixer}: nothing reaches the device");
        assert!(e.is_muted());

        e.set_muted(false);
        let unmuted = settled(&mut ear);
        assert!(unmuted > 0.1, "{mixer}: heard once let go: {unmuted}");
        eprintln!("[2071] {mixer}: RMS muted {heard:.4}, let go {unmuted:.4}");
    }
}

#[test]
fn a_run_scale_holds_under_every_volume_the_game_sets_on_both_mixers() {
    for (mut e, mut ear, mixer) in both_mixers("") {
        e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
        let full = settled(&mut ear);

        // `--music-volume 0.5`, then the game fades its music in
        e.set_run_scale(Bus::MUSIC, 0.5);
        e.set_bus_volume(Bus::MUSIC, 1.0);
        let scaled = settled(&mut ear);
        assert!(
            (scaled / full - 0.5).abs() < 0.01,
            "{mixer}: the flag outlives the script's set: {scaled} vs {full}"
        );
        assert_eq!(e.bus_volume(Bus::MUSIC), Some(1.0), "the game's alone");
        eprintln!(
            "[2071] {mixer}: RMS music {full:.4}, --music-volume 0.5 after a set to 1 {scaled:.4}"
        );

        // `--music-volume 0`: no fade brings it back
        e.set_run_scale(Bus::MUSIC, 0.0);
        e.set_bus_volume(Bus::MUSIC, 1.0);
        assert_eq!(settled(&mut ear), 0.0, "{mixer}: muted music");
    }
}

/// #2074 on #2071: `set_bus_volume("master", 0.0, 2.0)` fades the whole mix
/// in one command to the main track, as a bus's fade is one.
#[test]
fn master_fades_in_one_command() {
    let mut e = AudioEngine::silent();
    let link = Link::default();
    e.start_remote(link.clone());
    link.take();
    e.fade_bus_volume_named("master", 0.0, 2.0).unwrap();
    let sent: Vec<Command> = Reader::new(&link.take().batch).collect();
    assert_eq!(
        sent,
        [Command::BusVolume {
            bus: BUS_MAIN,
            db: -60.0,
            tween: 2.0,
        }]
    );
    assert_eq!(e.main_volume(), 0.0);
}

#[test]
fn a_mixer_started_later_opens_muted_and_at_the_games_master() {
    let mut e = AudioEngine::silent();
    e.set_main_volume(0.5);
    let link = Link::default();
    e.start_remote(link.clone());
    let sent: Vec<Command> = Reader::new(&link.take().batch).collect();
    assert!(
        sent.contains(&Command::BusVolume {
            bus: BUS_MAIN,
            db: 20.0 * 0.5f32.log10(),
            tween: 0.0,
        }),
        "{sent:?}"
    );

    let mut e = AudioEngine::silent();
    e.set_muted(true);
    let link = Link::default();
    e.start_remote(link.clone());
    let sent: Vec<Command> = Reader::new(&link.take().batch).collect();
    assert!(
        sent.contains(&Command::BusVolume {
            bus: BUS_MAIN,
            db: -60.0,
            tween: 0.0,
        }),
        "{sent:?}"
    );
}

/// FlintKart#78: the player's saved volumes, read at a run's start with the
/// mixer already open, land at once. A fade from unity let the first
/// frame's sounds through at full volume: a click with master at 0.
#[test]
fn saved_volumes_land_at_once_on_an_open_mixer() {
    let mut e = AudioEngine::silent();
    let link = Link::default();
    e.start_remote(link.clone());
    link.take();
    e.load_user_bus_volumes([("master".to_string(), 0.0), ("music".to_string(), 0.25)]);
    let sent: Vec<Command> = Reader::new(&link.take().batch).collect();
    assert!(
        sent.contains(&Command::BusVolume {
            bus: BUS_MAIN,
            db: -60.0,
            tween: 0.0,
        }),
        "{sent:?}"
    );
    let music: Vec<f64> = sent
        .iter()
        .filter_map(|c| match c {
            Command::BusVolume { bus, tween, .. } if *bus == Bus::MUSIC.index() as u8 => {
                Some(f64::from(*tween))
            }
            _ => None,
        })
        .collect();
    assert_eq!(music, [0.0], "{sent:?}");
}

/// #2158 on the main track: `set_bus_volume("master", 0.0)` and a fade up
/// over a second on one frame rise from silence (-30 dB half-way), not
/// from where the master was, on both mixers.
#[test]
fn a_set_and_a_fade_of_the_master_on_one_frame_rise_from_the_set_on_both_mixers() {
    for (mut e, mut ear, mixer) in both_mixers(WORLD) {
        three_loops(&mut e);
        let full = settled(&mut ear);
        e.set_bus_volume_named("master", 0.0).unwrap();
        e.fade_bus_volume_named("master", 1.0, 1.0).unwrap();
        // A frame's mixing, then the frame's follow.
        ear.loudness(6);
        e.update_ducks([]);
        // 0.48 s to 0.52 s in.
        ear.loudness(188 - 6 - 8);
        let half = ear.loudness(16);
        let db = 20.0 * (half / full).log10();
        assert!((db - -30.0).abs() < 2.0, "{mixer}: half-way up: {db} dB");
    }
}
