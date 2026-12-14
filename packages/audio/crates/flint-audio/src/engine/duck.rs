//! A bus ducking under another, and a low-pass on every bus (#1218).
//!
//! A duck needs no level metering: the engine knows what it started on
//! each bus (keyed sounds, placed one-shots, the unkeyed one-shots in
//! `tails`), and [`AudioSync`](crate::sync::AudioSync) knows its
//! `audio_source`s. Once a frame [`update_ducks`](AudioEngine::update_ducks)
//! asks which buses have something sounding (a sound on a child bus counts
//! for its parents), and a bus whose `under` bus does tweens down by its
//! duck over `attack`, and back over `release` once nothing does. The dip
//! is a bus volume, so it reaches either mixer through
//! `MixerBackend::set_bus_volume` like any other, multiplied with the
//! volume the game asked for.

use super::bus_level::{fade_secs, MIN_TWEEN};
use super::jump::Knob;
use super::{AudioEngine, Bus};
use crate::bus::clamp_lowpass;
use flint_core::Result;
#[cfg(test)]
use web_time::Instant;

impl AudioEngine {
    /// A bus's own low-pass cutoff, Hz: 20000 is open, lower muffles what
    /// plays on it and on the buses under it, and nothing else. It holds
    /// until changed, and a mixer started later opens at it.
    pub fn set_bus_lowpass(&mut self, bus: Bus, hz: f64) {
        self.fade_bus_lowpass(bus, hz, MIN_TWEEN);
    }

    /// Glide a bus's own low-pass to `hz` over `secs` seconds (#2074),
    /// evenly in pitch, as the mixer's filter runs it: 20 kHz to 500 Hz
    /// passes 3.2 kHz half-way. `secs` under a frame is a frame.
    pub fn fade_bus_lowpass(&mut self, bus: Bus, hz: f64, secs: f64) {
        let Some(slot) = self.bus_lowpass.get_mut(bus.index()) else {
            tracing::warn!("[flint-audio] set_bus_lowpass: no bus {}", bus.index());
            return;
        };
        let hz = clamp_lowpass(hz);
        if *slot == hz {
            return;
        }
        *slot = hz;
        self.send_level(Knob::BusLowpass(bus), hz as f32, fade_secs(secs));
    }

    /// [`set_bus_lowpass`](Self::set_bus_lowpass) by name (a script's
    /// `set_bus_lowpass("sfx", 800)`). A name that is no bus changes
    /// nothing and is reported once, naming the buses there are.
    pub fn set_bus_lowpass_named(&mut self, name: &str, hz: f64) -> Result<()> {
        self.fade_bus_lowpass_named(name, hz, MIN_TWEEN)
    }

    /// [`fade_bus_lowpass`](Self::fade_bus_lowpass) by name (a script's
    /// `set_bus_lowpass("sfx", 500, 1.5)`), reported as
    /// [`set_bus_lowpass_named`](Self::set_bus_lowpass_named) is.
    pub fn fade_bus_lowpass_named(&mut self, name: &str, hz: f64, secs: f64) -> Result<()> {
        let bus = self.named_bus(name, "set_bus_lowpass")?;
        self.fade_bus_lowpass(bus, hz, secs);
        Ok(())
    }

    /// A bus's low-pass cutoff as last asked for, Hz.
    pub fn bus_lowpass(&self, bus: Bus) -> Option<f64> {
        self.bus_lowpass.get(bus.index()).copied()
    }

    /// Whether a bus is ducked now: its duck's `under` bus has something
    /// sounding, as of the last [`update_ducks`](Self::update_ducks).
    pub fn is_ducked(&self, bus: Bus) -> bool {
        self.ducked.get(bus.index()).copied().unwrap_or(false)
    }

    /// Each bus, by number: whether something is sounding on it or on a
    /// bus under it. `also` are the buses of sounds the engine doesn't
    /// hold, playing now (an `audio_source`'s).
    pub fn sounding_buses(&self, also: impl IntoIterator<Item = Bus>) -> Vec<bool> {
        let mut sounding = vec![false; self.buses.len()];
        for bus in self.sounding(self.now(), also) {
            for up in self.buses.with_parents(bus) {
                sounding[up.index()] = true;
            }
        }
        sounding
    }

    /// Once a frame: duck each bus whose `under` bus has something
    /// sounding, and bring back each whose hasn't, over the duck's attack
    /// or release. `also` as for [`sounding_buses`](Self::sounding_buses).
    pub fn update_ducks(&mut self, also: impl IntoIterator<Item = Bus>) {
        let sounding = self.sounding_buses(also);
        let turns: Vec<(Bus, bool, f64)> = self
            .buses
            .iter()
            .filter_map(|(bus, decl)| {
                let duck = decl.duck?;
                let down = sounding[duck.under.index()];
                (down != self.ducked[bus.index()]).then_some((
                    bus,
                    down,
                    if down { duck.attack } else { duck.release },
                ))
            })
            .collect();
        for (bus, down, tween) in turns {
            self.ducked[bus.index()] = down;
            if down {
                let name = self.buses.decl(bus).map(|d| d.name.clone());
                self.account.ducked(&name.unwrap_or_default());
            }
            self.send_bus_volume(bus, tween);
        }
        // A fade's next stretch, past a duck's turn in it (#2074), and a
        // fade that waited for a set to land (#2158)
        self.follow_bus_levels(self.now());
        self.follow_jumps();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::KeyedPlay;
    use super::*;
    use crate::bus::Buses;
    use crate::remote::protocol::{Command, Reader};
    use crate::remote::Link;
    use std::time::Duration;

    fn engine(manifest: &str) -> (AudioEngine, Link) {
        let mut engine = AudioEngine::silent();
        engine
            .load_sound_from_samples("line", 44_100, &[&tone()])
            .unwrap();
        // A tenth of a second.
        engine
            .load_sound_from_samples("blip", 44_100, &[&tone()[..4410]])
            .unwrap();
        engine.set_buses(&Buses::from_manifest(&manifest.parse().unwrap(), "flint.toml").unwrap());
        let link = Link::default();
        engine.start_remote(link.clone());
        link.take();
        (engine, link)
    }

    /// The bus volumes sent since the last look.
    fn volumes(link: &Link) -> Vec<(u8, f32, f32)> {
        let out = link.take();
        Reader::new(&out.batch)
            .filter_map(|c| match c {
                Command::BusVolume { bus, db, tween } => Some((bus, db, tween)),
                _ => None,
            })
            .collect()
    }

    /// The last bus volume sent since the last look.
    fn last(link: &Link) -> (u8, f32, f32) {
        *volumes(link).last().expect("a bus volume")
    }

    const DUCKING: &str = r#"
        [audio.buses.music]
        volume = 0.5
        duck = { under = "voice", by_db = -12, attack = 0.08, release = 0.6 }
        [audio.buses.voice]
        [audio.buses.narrator]
        parent = "voice"
    "#;

    /// #1217 under #1218: the player's own volume is one more factor. A
    /// duck under a player's 0.4 is heard at game x player x duck, a slider
    /// moved while ducked keeps the duck, and the duck lets go to game x
    /// player, never to the game's alone.
    #[test]
    fn a_duck_rides_on_the_players_own_volume() {
        let (mut e, link) = engine(DUCKING);
        let voice = e.bus("voice").unwrap();
        e.set_user_bus_volume("music", 0.4).unwrap();
        let (_, db, _) = volumes(&link)[0];
        assert!((db - 20.0 * 0.2f32.log10()).abs() < 1e-3, "0.5 x 0.4");

        let play = KeyedPlay {
            bus: voice,
            looping: true,
            ..Default::default()
        };
        e.play_keyed(1, "line", play).unwrap();
        e.update_ducks([]);
        // After a jump to the slider's level, sent a moment ago (#2158).
        let (_, db, _) = last(&link);
        assert!((db - (20.0 * 0.2f32.log10() - 12.0)).abs() < 1e-3, "{db}");

        // The slider moves while the line plays: still ducked.
        e.set_user_bus_volume("music", 0.8).unwrap();
        let (_, db, _) = volumes(&link)[0];
        assert!((db - (20.0 * 0.4f32.log10() - 12.0)).abs() < 1e-3, "{db}");

        e.stop_keyed(1, Duration::ZERO);
        e.update_ducks([]);
        let (_, db, _) = last(&link);
        assert!((db - 20.0 * 0.4f32.log10()).abs() < 1e-3, "{db}");
        assert_eq!(e.user_bus_volume("music"), 0.8);
    }

    #[test]
    fn music_ducks_while_a_keyed_line_plays_and_comes_back_after() {
        let (mut e, link) = engine(DUCKING);
        let voice = e.bus("voice").unwrap();
        e.update_ducks([]);
        assert!(volumes(&link).is_empty(), "nothing plays: no duck");

        let play = KeyedPlay {
            bus: voice,
            looping: true,
            ..Default::default()
        };
        e.play_keyed(1, "line", play).unwrap();
        e.update_ducks([]);
        assert!(e.is_ducked(Bus::MUSIC));
        // 0.5, twelve decibels down, over the attack.
        let down = 20.0 * 0.5f32.log10() - 12.0;
        let sent = volumes(&link);
        // The level the mixer was opened with a frame's tween to a moment
        // ago goes first as a jump (#2158), so the attack starts from it.
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!((sent[0].0, sent[0].2), (Bus::MUSIC.code(), 0.0));
        assert!((sent[0].1 - 20.0 * 0.5f32.log10()).abs() < 1e-3);
        let (bus, db, tween) = sent[1];
        assert_eq!(bus, Bus::MUSIC.code());
        assert!((db - down).abs() < 1e-3 && (tween - 0.08).abs() < 1e-6);
        e.update_ducks([]);
        assert!(volumes(&link).is_empty(), "sent once, not every frame");

        // The game turns music down meanwhile: the duck stays on top.
        e.set_bus_volume(Bus::MUSIC, 0.25);
        let (_, db, _) = volumes(&link)[0];
        assert!((db - (20.0 * 0.25f32.log10() - 12.0)).abs() < 1e-3);

        e.stop_keyed(1, Duration::ZERO);
        e.update_ducks([]);
        assert!(!e.is_ducked(Bus::MUSIC));
        let (_, db, tween) = last(&link);
        assert!((db - 20.0 * 0.25f32.log10()).abs() < 1e-3 && (tween - 0.6).abs() < 1e-6);
    }

    #[test]
    fn a_sound_on_a_bus_under_voice_and_an_unkeyed_one_shot_duck_it_too() {
        let (mut e, link) = engine(DUCKING);
        let narrator = e.bus("narrator").unwrap();
        // A one-shot nobody keeps a key for (an extension's), a tenth of a
        // second, on the bus under voice.
        e.play_non_spatial("blip", 1.0, 1.0, false, narrator)
            .unwrap();
        e.update_ducks([]);
        assert!(e.is_ducked(Bus::MUSIC), "a child's sound is its parent's");
        std::thread::sleep(Duration::from_millis(130));
        e.cleanup_finished_oneshots();
        e.update_ducks([]);
        assert!(!e.is_ducked(Bus::MUSIC), "back once it has played out");
        // A jump to the opening level (#2158), down, and back.
        assert_eq!(volumes(&link).len(), 3);

        // What the host says is sounding (an audio_source's bus) counts.
        let voice = e.bus("voice").unwrap();
        e.update_ducks([voice]);
        assert!(e.is_ducked(Bus::MUSIC));
        // Sfx sounding is nothing to music.
        e.update_ducks([Bus::SFX]);
        assert!(!e.is_ducked(Bus::MUSIC));
    }

    // ── Both mixers, heard (#1218's "on both mixers") ──

    use super::super::test_mixers::{bright, looping, tone, Ear};

    /// An engine with `manifest`'s buses and the two tones, mixing on each
    /// mixer in turn.
    pub(in crate::engine) fn both_mixers(manifest: &str) -> [(AudioEngine, Ear, &'static str); 2] {
        super::super::test_mixers::both_mixers(manifest, &[("bright", bright()), ("line", tone())])
    }

    /// `bus` alone, a loop of `sound`: how loud it is.
    fn alone(e: &mut AudioEngine, ear: &mut Ear, key: u64, sound: &str, bus: Bus) -> f32 {
        e.play_keyed(key, sound, looping(bus, 1.0)).unwrap();
        ear.loudness(8);
        let l = ear.loudness(40);
        e.stop_keyed(key, Duration::ZERO);
        ear.loudness(8);
        l
    }

    #[test]
    fn set_bus_lowpass_on_sfx_muffles_sfx_and_not_music_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers("") {
            let sfx = alone(&mut e, &mut ear, 1, "bright", Bus::SFX);
            let music = alone(&mut e, &mut ear, 2, "bright", Bus::MUSIC);
            assert!(
                (sfx - 0.3536).abs() < 0.01,
                "{mixer}: open, the tone: {sfx}"
            );
            assert!((music - sfx).abs() < 0.005, "{mixer}: {music}");

            e.set_bus_lowpass_named("sfx", 800.0).unwrap();
            let muffled = alone(&mut e, &mut ear, 3, "bright", Bus::SFX);
            let still = alone(&mut e, &mut ear, 4, "bright", Bus::MUSIC);
            assert!(
                muffled < sfx * 0.1,
                "{mixer}: sfx muffled: {muffled} vs {sfx}"
            );
            assert!(
                (still - music).abs() < 0.005,
                "{mixer}: music untouched: {still}"
            );

            e.set_bus_lowpass_named("sfx", 20_000.0).unwrap();
            let open = alone(&mut e, &mut ear, 5, "bright", Bus::SFX);
            assert!((open - sfx).abs() < 0.005, "{mixer}: open again: {open}");
        }
    }

    #[test]
    fn music_ducks_under_a_voice_line_and_comes_back_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers(DUCKING) {
            let voice = e.bus("voice").unwrap();
            e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
            e.update_ducks([]);
            ear.loudness(8);
            // Music at 0.5, the tone 0.5: RMS 0.177.
            let full = ear.loudness(40);
            assert!((full - 0.1768).abs() < 0.01, "{mixer}: {full}");

            // A line on voice, heard so quietly it adds nothing.
            e.play_keyed(2, "line", looping(voice, 0.0)).unwrap();
            e.update_ducks([]);
            // A frame on: a duck a moment after the opening level waits
            // for kira here to take it (#2158).
            ear.loudness(6);
            e.update_ducks([]);
            ear.loudness(34); // the 80 ms attack
            let ducked = ear.loudness(40);
            assert!(
                (ducked / full - 0.2512).abs() < 0.02,
                "{mixer}: twelve decibels down: {ducked} vs {full}"
            );

            e.stop_keyed(2, Duration::ZERO);
            e.update_ducks([]);
            ear.loudness(240); // the 0.6 s release
            let back = ear.loudness(40);
            assert!(
                (back - full).abs() < 0.005,
                "{mixer}: back: {back} vs {full}"
            );
        }
    }

    /// #2068's done-when, on both mixers: a meter per bus from
    /// `bus_level`, which falls when `set_bus_volume` turns the bus down
    /// and when a duck takes it, and comes back with the release.
    #[test]
    fn a_bus_level_falls_with_its_volume_and_under_a_duck_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers(DUCKING) {
            let voice = e.bus("voice").unwrap();
            let rms = |e: &AudioEngine, bus| e.bus_level(bus).rms();
            e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
            e.update_ducks([]);
            ear.loudness(8);
            ear.levels(&mut e, 40);
            // Music at 0.5, the tone 0.5: RMS 0.177, on music and in all.
            let full = rms(&e, Bus::MUSIC);
            assert!((full - 0.1768).abs() < 0.01, "{mixer}: {full}");
            assert!((e.main_level().rms() - full).abs() < 0.005, "{mixer}");
            assert!(e.bus_level(Bus::SFX).is_silent(), "{mixer}: sfx is quiet");
            let own = e.keyed_level(1).unwrap().rms();
            assert!(
                (own - 0.3536).abs() < 0.01,
                "{mixer}: the sound's own: {own}"
            );
            assert_eq!(e.sounds_playing([]).0, 1);

            // Turned down to a quarter: half as loud as at 0.5.
            e.set_bus_volume(Bus::MUSIC, 0.25);
            ear.loudness(8);
            ear.levels(&mut e, 40);
            let down = rms(&e, Bus::MUSIC);
            assert!(
                (down / full - 0.5).abs() < 0.02,
                "{mixer}: {down} vs {full}"
            );
            let own = e.keyed_level(1).unwrap().rms();
            assert!(
                (own - 0.3536).abs() < 0.01,
                "{mixer}: the sound's own is as loud"
            );

            // A line on voice ducks music twelve decibels.
            e.play_keyed(2, "line", looping(voice, 0.0)).unwrap();
            e.update_ducks([]);
            assert!(
                e.bus_duck_db(Bus::MUSIC) > -1.0,
                "{mixer}: the attack starts at 0"
            );
            // A frame on: a duck a moment after a set waits for kira here
            // to take it (#2158).
            ear.loudness(6);
            e.update_ducks([]);
            ear.loudness(34); // the 80 ms attack, mixed
            std::thread::sleep(Duration::from_millis(100)); // and on the clock
            assert!((e.bus_duck_db(Bus::MUSIC) + 12.0).abs() < 1e-9, "{mixer}");
            assert_eq!(e.bus_duck_db(voice), 0.0);
            ear.levels(&mut e, 40);
            let ducked = rms(&e, Bus::MUSIC);
            assert!(
                (ducked / down - 0.2512).abs() < 0.02,
                "{mixer}: twelve decibels down: {ducked} vs {down}"
            );
            let (all, on) = e.sounds_playing([]);
            assert_eq!((all, on[Bus::MUSIC.index()], on[voice.index()]), (2, 1, 1));

            e.stop_keyed(2, Duration::ZERO);
            e.update_ducks([]);
            std::thread::sleep(Duration::from_millis(30));
            let releasing = e.bus_duck_db(Bus::MUSIC);
            assert!(
                (-12.0..-0.5).contains(&releasing),
                "{mixer}: along the 0.6 s release: {releasing}"
            );
            ear.loudness(240); // the release, mixed
            ear.levels(&mut e, 40);
            let back = rms(&e, Bus::MUSIC);
            assert!(
                (back - down).abs() < 0.005,
                "{mixer}: back: {back} vs {down}"
            );

            e.stop_keyed(1, Duration::ZERO);
            ear.loudness(8);
            ear.levels(&mut e, 40);
            assert!(e.bus_level(Bus::MUSIC).is_silent(), "{mixer}: stopped");
            assert_eq!(e.keyed_level(1), None, "no sound under that key");
        }
    }

    /// #2068: a keyed sound's volume and pitch along their fades, and its
    /// place in its file, on both mixers.
    #[test]
    fn a_keyed_sounds_volume_pitch_and_place_read_back_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers("") {
            let play = KeyedPlay {
                volume: 0.5,
                pitch: 1.0,
                looping: true,
                bus: Bus::SFX,
                ..Default::default()
            };
            e.play_keyed(7, "line", play).unwrap();
            assert!((e.keyed_volume(7).unwrap() - 0.5).abs() < 1e-6);
            assert_eq!(e.keyed_pitch(7), Some(1.0));
            assert_eq!(e.keyed_volume(8), None, "{mixer}: no such key");

            // 40 renders of 128 frames at 48 kHz: 0.107 s into the file.
            ear.loudness(40);
            ear.report();
            let at = e.keyed_playhead(7).expect("reported");
            assert!(
                (at - 40.0 * 128.0 / 48_000.0).abs() < 0.003,
                "{mixer}: {at}"
            );

            // Long fades: read where they are, not where they go.
            e.set_keyed_volume(7, 0.25, Duration::from_secs(10));
            e.set_keyed_pitch(7, 2.0, Duration::from_secs(10));
            let v = e.keyed_volume(7).unwrap();
            assert!((v - 0.5).abs() < 0.01, "{mixer}: {v}");
            let p = e.keyed_pitch(7).unwrap();
            assert!((p - 1.0).abs() < 0.01, "{mixer}: {p}");

            // Short ones arrive.
            e.set_keyed_volume(7, 0.25, Duration::ZERO);
            e.set_keyed_pitch(7, 2.0, Duration::ZERO);
            std::thread::sleep(Duration::from_millis(20));
            assert!((e.keyed_volume(7).unwrap() - 0.25).abs() < 1e-6, "{mixer}");
            assert_eq!(e.keyed_pitch(7), Some(2.0));

            // The loop is a second long; at double speed it wraps.
            ear.loudness(200);
            ear.report();
            let at = e.keyed_playhead(7).unwrap();
            assert!((0.0..1.0).contains(&at), "{mixer}: wrapped: {at}");
        }
    }

    #[test]
    fn a_silent_engine_measures_silence_and_still_counts_what_it_was_asked() {
        let (mut e, link) = engine(DUCKING);
        drop(link);
        e.update_levels();
        assert!(e.main_level().is_silent());
        assert!(e.bus_level(Bus::MUSIC).is_silent());
        assert_eq!(e.sounds_playing([Bus::SFX]), (1, vec![1, 0, 0, 0]));
    }

    #[test]
    fn a_bus_lowpass_is_sent_clamped_and_kept_for_a_mixer_started_later() {
        let mut e = AudioEngine::silent();
        e.set_buses(
            &Buses::from_manifest(
                &"[audio.buses.radio]\nlowpass = 2500\n".parse().unwrap(),
                "flint.toml",
            )
            .unwrap(),
        );
        e.set_bus_lowpass(Bus::SFX, 800.0);
        e.set_bus_lowpass(Bus::MUSIC, 1e9);
        assert_eq!(e.bus_lowpass(Bus::SFX), Some(800.0));
        assert_eq!(e.bus_lowpass(Bus::MUSIC), Some(20_000.0), "clamped open");
        assert!(e.set_bus_lowpass_named("nope", 100.0).is_err());

        let link = Link::default();
        e.start_remote(link.clone());
        let sent: Vec<Command> = Reader::new(&link.take().batch).collect();
        assert!(sent.contains(&Command::BusLowpass {
            bus: Bus::SFX.code(),
            hz: 800.0,
            tween: 0.0,
        }));
        assert!(sent.contains(&Command::BusNew {
            bus: 2,
            parent: crate::remote::protocol::BUS_MAIN,
            db: 0.0,
            lowpass: 2500.0,
        }));
        assert!(
            !sent
                .iter()
                .any(|c| matches!(c, Command::BusLowpass { bus: 1, .. })),
            "music is open: nothing to send"
        );
    }

    // ── Fades (#2074) ──

    /// `quanta` renders, and the loudness of the last `last` of them.
    fn tail_loudness(ear: &mut Ear, quanta: usize, last: usize) -> f32 {
        ear.loudness(quanta - 2 * last);
        // `loudness` measures the second half of what it renders.
        ear.loudness(2 * last)
    }

    fn db_of(ratio: f32) -> f32 {
        20.0 * ratio.log10()
    }

    /// The issue's done-when: `set_bus_volume("music", 0.0, 2.0)` reaches
    /// the mixer as one command with a two-second tween, and the bus is
    /// half-way down (in decibels, where a fade sounds even: -30 of its
    /// -60) a second in, on both mixers.
    #[test]
    fn a_bus_fade_is_one_command_and_half_way_down_at_half_time_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers("") {
            e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
            ear.loudness(8);
            let full = ear.loudness(40);
            assert!((full - 0.3536).abs() < 0.01, "{mixer}: {full}");

            e.fade_bus_volume_named("music", 0.0, 2.0).unwrap();
            if let Ear::Worklet(link, worklet) = &mut ear {
                let out = link.take();
                let sent: Vec<(u8, f32, f32)> = Reader::new(&out.batch)
                    .filter_map(|c| match c {
                        Command::BusVolume { bus, db, tween } => Some((bus, db, tween)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(sent, [(Bus::MUSIC.code(), -60.0, 2.0)], "one command");
                worklet.apply(&out.batch);
            }
            // 375 quanta a second at 48 kHz: the 16 from 0.98 s to 1.02 s.
            let at_one = tail_loudness(&mut ear, 375 + 8, 16);
            let down = db_of(at_one / full);
            assert!((down - -30.0).abs() < 1.0, "{mixer}: half-way: {down} dB");
            // And all the way at two.
            let at_two = tail_loudness(&mut ear, 400, 16);
            assert!(db_of(at_two / full) < -58.0, "{mixer}: {at_two}");
        }
    }

    /// #2158: `set_bus_volume("music", 0.0)` and then
    /// `set_bus_volume("music", 0.3, 1.0)` on one frame is heard rising
    /// from silence, as the engine has it (-60 to -10.46 dB over the
    /// second: -40.2 at 0.4 s, -20.4 at 0.8 s), not falling from where the
    /// bus was (-4.2 at 0.4 s before), on both mixers. The engine follows
    /// once a frame; the ear renders one between.
    #[test]
    fn a_set_and_a_fade_on_one_frame_rise_from_the_set_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers("") {
            e.play_keyed(1, "line", looping(Bus::MUSIC, 1.0)).unwrap();
            ear.loudness(8);
            let full = ear.loudness(40);

            e.set_bus_volume_named("music", 0.0).unwrap();
            e.fade_bus_volume_named("music", 0.3, 1.0).unwrap();
            let model = 20.0 * e.bus_amplitude(Bus::MUSIC, e.now()).log10();
            assert!(model < -59.0, "{mixer}: from silence: {model}");
            // A frame's mixing (6 quanta), then the frame's follow.
            ear.loudness(6);
            e.update_ducks([]);
            let first = db_of(ear.loudness(4) / full);
            assert!(first < -50.0, "{mixer}: just after: {first} dB");
            // 0.38 s to 0.42 s in, and 0.78 s to 0.82 s.
            for (quanta, want) in [(150 - 10, -40.2), (150, -20.4)] {
                let heard = db_of(tail_loudness(&mut ear, quanta, 16) / full);
                assert!(
                    (heard - want).abs() < 2.0,
                    "{mixer}: {heard} dB, not {want}"
                );
            }
            let end = db_of(tail_loudness(&mut ear, 120, 16) / full);
            assert!((end - -10.46).abs() < 0.5, "{mixer}: at the end {end}");
        }
    }

    /// A low-pass glides in pitch: from 20 kHz to 500 Hz over a second it
    /// is at 3.2 kHz (their geometric mean) half-way, where a 3 kHz tone
    /// is about 5.6 dB down; a glide in Hz would be at 10 kHz there and
    /// leave it within a decibel. Each bus's filter and the master's, on
    /// both mixers.
    #[test]
    fn a_lowpass_glides_evenly_in_pitch_on_a_bus_and_the_master_on_both_mixers() {
        for master in [false, true] {
            for (mut e, mut ear, mixer) in both_mixers("") {
                e.play_keyed(1, "bright", looping(Bus::SFX, 1.0)).unwrap();
                ear.loudness(8);
                let open = ear.loudness(40);
                if master {
                    e.fade_filter_cutoff(500.0, 1.0);
                } else {
                    e.fade_bus_lowpass_named("sfx", 500.0, 1.0).unwrap();
                }
                // 0.48 s to 0.52 s in.
                let half = tail_loudness(&mut ear, 188 + 8, 16);
                let down = db_of(half / open);
                let which = if master { "master" } else { "sfx" };
                assert!(
                    (-7.5..-4.0).contains(&down),
                    "{mixer}, {which}: half-way {down} dB"
                );
                let end = tail_loudness(&mut ear, 300, 16);
                assert!(
                    db_of(end / open) < -25.0,
                    "{mixer}, {which}: at 500 Hz: {end}"
                );
                assert_eq!(
                    if master {
                        e.filter_cutoff
                    } else {
                        e.bus_lowpass(Bus::SFX).unwrap()
                    },
                    500.0
                );
            }
        }
    }

    /// A fade and a duck multiply (#2074): the duck turning half-way
    /// through a fade takes its twelve decibels over its attack, and the
    /// fade still ends where and when it was going to, ducked.
    #[test]
    fn a_duck_in_a_fade_dips_it_and_the_fade_keeps_its_end() {
        let (mut e, link) = engine(DUCKING);
        let voice = e.bus("voice").unwrap();
        e.fade_bus_volume(Bus::MUSIC, 0.05, 2.0);
        let sent = volumes(&link);
        // 0.5 (-6 dB) to 0.05 (-26 dB): one command, the whole fade, after
        // a jump to the level the mixer opened at a moment ago (#2158).
        assert_eq!(sent.len(), 2);
        assert!(
            (sent[1].1 - -26.02).abs() < 0.01 && sent[1].2 == 2.0,
            "{sent:?}"
        );

        e.play_keyed(1, "line", looping(voice, 1.0)).unwrap();
        e.update_ducks([]);
        let sent = volumes(&link);
        assert_eq!(sent.len(), 1, "{sent:?}");
        let (_, db, tween) = sent[0];
        // The attack's 80 ms: the fade a little on, the duck all the way.
        assert!((tween - 0.08).abs() < 1e-3, "{tween}");
        assert!((db - (-6.02 - 0.8 - 12.0)).abs() < 0.1, "{db}");

        // Past the attack, the rest of the fade, ducked, on its own clock.
        let later = Instant::now() + Duration::from_millis(100);
        e.follow_bus_levels(later);
        let sent = volumes(&link);
        assert_eq!(sent.len(), 1, "{sent:?}");
        let (_, db, tween) = sent[0];
        assert!((db - (-26.02 - 12.0)).abs() < 0.01, "{db}");
        assert!((tween - 1.9).abs() < 0.01, "{tween}");
        e.follow_bus_levels(later + Duration::from_secs(3));
        assert!(volumes(&link).is_empty(), "nothing more");
    }
}
