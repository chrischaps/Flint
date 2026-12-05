//! A reverb and an echo on every bus (#2077).
//!
//! What each is, is the bus's (its manifest's `reverb` and `echo`, or the
//! defaults); a game turns the mix up and down. The mixers have both on
//! every bus from the start, not run until turned up
//! ([`bus_space`](crate::bus_space)), so a script may put a room on any
//! bus, `sfx` included.

use super::{AudioEngine, Bus, Echo, Reverb};
use crate::bus::clamp_mix;
use flint_core::Result;
use std::time::Duration;

/// The shortest fade of a mix, seconds, so a cut never clicks.
const MIN_FADE: f64 = 0.016;

impl AudioEngine {
    /// Turn a bus's reverb to `mix` (0..1: how much of what is heard is the
    /// room) over `fade`. It holds until changed, and a mixer started later
    /// opens at it. The room itself is the bus's `reverb` in the manifest.
    pub fn set_bus_reverb(&mut self, bus: Bus, mix: f64, fade: Duration) {
        let Some(slot) = self.bus_reverb.get_mut(bus.index()) else {
            tracing::warn!("[flint-audio] set_bus_reverb: no bus {}", bus.index());
            return;
        };
        let mix = clamp_mix(mix);
        if slot.mix == mix {
            return;
        }
        slot.mix = mix;
        let reverb = *slot;
        self.mixer
            .set_bus_reverb(bus, reverb, fade.as_secs_f64().max(MIN_FADE));
    }

    /// Turn a bus's echo to `mix` (0..1) over `fade`, as its reverb. Its
    /// time and feedback are the bus's `echo` in the manifest.
    pub fn set_bus_echo(&mut self, bus: Bus, mix: f64, fade: Duration) {
        let Some(slot) = self.bus_echo.get_mut(bus.index()) else {
            tracing::warn!("[flint-audio] set_bus_echo: no bus {}", bus.index());
            return;
        };
        let mix = clamp_mix(mix);
        if slot.mix == mix {
            return;
        }
        slot.mix = mix;
        let echo = *slot;
        self.mixer
            .set_bus_echo(bus, echo, fade.as_secs_f64().max(MIN_FADE));
    }

    /// [`set_bus_reverb`](Self::set_bus_reverb) by name (a script's
    /// `set_bus_reverb("sfx", 0.4, 2)`). A name that is no bus changes
    /// nothing and is reported once, naming the buses there are.
    pub fn set_bus_reverb_named(&mut self, name: &str, mix: f64, fade: Duration) -> Result<()> {
        let bus = self.named_bus(name, "set_bus_reverb")?;
        self.set_bus_reverb(bus, mix, fade);
        Ok(())
    }

    /// [`set_bus_echo`](Self::set_bus_echo) by name, as the reverb's.
    pub fn set_bus_echo_named(&mut self, name: &str, mix: f64, fade: Duration) -> Result<()> {
        let bus = self.named_bus(name, "set_bus_echo")?;
        self.set_bus_echo(bus, mix, fade);
        Ok(())
    }

    /// A bus's reverb as last asked for.
    pub fn bus_reverb(&self, bus: Bus) -> Option<Reverb> {
        self.bus_reverb.get(bus.index()).copied()
    }

    /// A bus's echo as last asked for.
    pub fn bus_echo(&self, bus: Bus) -> Option<Echo> {
        self.bus_echo.get(bus.index()).copied()
    }

    /// A bus's reverb and echo as a manifest has them.
    pub(super) fn set_space(&mut self, bus: Bus, reverb: Reverb, echo: Echo) {
        let i = bus.index();
        if self.bus_reverb[i] != reverb {
            self.bus_reverb[i] = reverb;
            self.mixer.set_bus_reverb(bus, reverb, MIN_FADE);
        }
        if self.bus_echo[i] != echo {
            self.bus_echo[i] = echo;
            self.mixer.set_bus_echo(bus, echo, MIN_FADE);
        }
    }

    /// Give a bus just made in the mixer the reverb and echo it has, if
    /// either is turned up (a mixer makes a bus dry).
    pub(super) fn open_space(&mut self, bus: Bus) {
        let (reverb, echo) = (self.bus_reverb[bus.index()], self.bus_echo[bus.index()]);
        if reverb.mix > 0.0 {
            self.mixer.set_bus_reverb(bus, reverb, 0.0);
        }
        if echo.mix > 0.0 {
            self.mixer.set_bus_echo(bus, echo, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_mixers::{both_mixers, click, db, noise, Ear};
    use super::super::{KeyedPlay, SendTo};
    use super::*;
    use crate::bus::Buses;
    use crate::remote::protocol::{Command, Reader};
    use crate::remote::Link;

    const PLACES: &str = r#"
        [audio.buses.cave]
        reverb = { mix = 0.5, feedback = 0.9, damping = 0.2 }
        [audio.buses.shore]
        echo = { time = 0.5, feedback = 0.5, mix = 0.5 }
        [audio.buses.hall]
        reverb = { mix = 1, feedback = 0.9 }
        [audio.buses.dry]
    "#;

    fn on(bus: Bus) -> KeyedPlay {
        KeyedPlay {
            bus,
            ..Default::default()
        }
    }

    /// A click on `bus`, and 1.5 s of what is heard from it.
    fn ring(e: &mut AudioEngine, ear: &mut Ear, bus: Bus) -> Vec<f32> {
        // A mixer just opened reaches its mixes over its first quantum.
        ear.listen(0.05);
        e.play_keyed(1, "click", on(bus)).unwrap();
        ear.listen(1.5)
    }

    fn ring_on(e: &mut AudioEngine, ear: &mut Ear, bus: &str) -> Vec<f32> {
        let bus = e.bus(bus).unwrap();
        ring(e, ear, bus)
    }

    fn loudest(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |p, s| p.max(s.abs()))
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn at(secs: f64) -> usize {
        (secs * 48_000.0) as usize
    }

    /// #2077's done-when: a click on a bus with a reverb has a tail after
    /// the click has ended, and on a dry bus none, on both mixers.
    #[test]
    fn a_click_on_a_bus_with_a_reverb_has_a_tail_and_on_a_dry_bus_none_on_both_mixers() {
        let mut heard = Vec::new();
        for (mut e, mut ear, mixer) in both_mixers(PLACES, &[("click", click())]) {
            let dry = ring_on(&mut e, &mut ear, "dry");
            assert!(loudest(&dry[..at(0.02)]) > 0.4, "{mixer}: the click");
            assert_eq!(loudest(&dry[at(0.02)..]), 0.0, "{mixer}: and nothing more");
            for bus in [Bus::SFX, Bus::MUSIC] {
                let built_in = ring(&mut e, &mut ear, bus);
                assert_eq!(loudest(&built_in[at(0.02)..]), 0.0, "{mixer}: dry");
            }

            let wet = ring_on(&mut e, &mut ear, "cave");
            assert!(loudest(&wet[..at(0.02)]) > 0.2, "{mixer}: the click");
            // The room's first echo is 25 ms off; then it dies away.
            let early = rms(&wet[at(0.05)..at(0.25)]);
            let late = rms(&wet[at(1.0)..at(1.2)]);
            assert!(db(early) > -60.0, "{mixer}: a tail: {} dB", db(early));
            assert!(
                db(late) < db(early) - 12.0 && db(late) > -110.0,
                "{mixer}: dying away: {} then {} dB",
                db(early),
                db(late)
            );
            heard.push(wet);
        }
        // Both mixers have the one effect: the same tail, sample for sample.
        let worst = heard[0]
            .iter()
            .zip(&heard[1])
            .fold(0.0f32, |w, (a, b)| w.max((a - b).abs()));
        assert!(worst < 1e-4, "the two mixers differ by {worst}");
    }

    #[test]
    fn an_echo_comes_back_at_its_time_and_dies_by_its_feedback_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers(PLACES, &[("click", click())]) {
            let heard = ring_on(&mut e, &mut ear, "shore");
            let peak = |from: f64| {
                let part = &heard[at(from - 0.005)..at(from + 0.03)];
                loudest(part)
            };
            let (first, second) = (peak(0.5), peak(1.0));
            // Equal power at a mix of a half: the echo is as loud as what
            // it repeats, and the next half that.
            let direct = loudest(&heard[..at(0.03)]);
            assert!(
                (first / direct - 1.0).abs() < 0.02,
                "{mixer}: {first} of {direct}"
            );
            assert!(
                (second / first - 0.5).abs() < 0.02,
                "{mixer}: {second} of {first}"
            );
            assert_eq!(loudest(&heard[at(0.1)..at(0.49)]), 0.0, "{mixer}: between");
        }
    }

    /// A mix turned up by a script on a bus whose manifest says nothing,
    /// faded, then down again; and the tail goes with it.
    #[test]
    fn a_mix_fades_up_on_any_bus_and_back_to_the_bus_as_it_was_on_both_mixers() {
        for (mut e, mut ear, mixer) in both_mixers("", &[("click", click())]) {
            e.set_bus_reverb_named("sfx", 0.5, Duration::from_millis(500))
                .unwrap();
            assert_eq!(e.bus_reverb(Bus::SFX).unwrap().mix, 0.5);
            ear.listen(0.6);
            let wet = ring(&mut e, &mut ear, Bus::SFX);
            assert!(loudest(&wet[at(0.05)..]) > 1e-3, "{mixer}: the room");

            e.set_bus_reverb_named("sfx", 0.0, Duration::ZERO).unwrap();
            ear.listen(0.1);
            let dry = ring(&mut e, &mut ear, Bus::SFX);
            assert_eq!(loudest(&dry[at(0.02)..]), 0.0, "{mixer}: dry again");
            assert!(loudest(&dry) > 0.4, "{mixer}: at full");
        }
    }

    /// A room's own loudness doesn't depend on how long its tail is: a
    /// steady noise through it, and nothing else, is as loud as it went in.
    #[test]
    fn a_rooms_level_doesnt_depend_on_its_tail() {
        for feedback in [0.5, 0.7, 0.85, 0.95] {
            let manifest = format!(
                "[audio.buses.room]\nreverb = {{ mix = 1, feedback = {feedback}, damping = 0 }}\n[audio.buses.dry]\n"
            );
            let [(mut e, mut ear, _), _] = both_mixers(&manifest, &[("noise", noise(8.0))]);
            let room = e.bus("room").unwrap();
            let dry = e.bus("dry").unwrap();
            e.play_keyed(1, "noise", on(dry)).unwrap();
            let dry = rms(&ear.listen(2.0));
            e.stop_keyed(1, Duration::ZERO);
            ear.listen(0.1);
            e.play_keyed(2, "noise", on(room)).unwrap();
            ear.listen(5.0); // until it is full
            let wet = rms(&ear.listen(2.0));
            let off = db(wet) - db(dry);
            assert!(off.abs() < 0.5, "feedback {feedback}: {off:+.2} dB");
        }
    }

    /// A reverb whose bus has been quiet long enough sleeps, and wakes to
    /// the next sound as if it never had.
    #[test]
    fn a_room_sleeps_when_its_tail_has_gone_and_wakes_to_the_next_sound() {
        for (mut e, mut ear, mixer) in both_mixers(PLACES, &[("click", click())]) {
            let cave = e.bus("cave").unwrap();
            let first = ring(&mut e, &mut ear, cave);
            ear.listen(8.0);
            assert_eq!(loudest(&ear.listen(0.2)), 0.0, "{mixer}: asleep");
            let again = ring(&mut e, &mut ear, cave);
            let worst = first
                .iter()
                .zip(&again)
                .fold(0.0f32, |w, (a, b)| w.max((a - b).abs()));
            assert!(worst < 1e-3, "{mixer}: off by {worst}");
        }
    }

    /// A send (#2077): the sound on its own bus, dry, and the hall's answer
    /// to it, at the send's volume, followed by its stop and its fades.
    #[test]
    fn a_sound_sent_to_a_hall_is_dry_on_its_own_bus_with_the_halls_tail_on_both_mixers() {
        for (mut e, mut ear, mixer) in
            both_mixers(PLACES, &[("click", click()), ("noise", noise(4.0))])
        {
            let hall = e.bus("hall").unwrap();
            let sent = |volume| KeyedPlay {
                send: Some(SendTo { bus: hall, volume }),
                ..Default::default()
            };
            let tail = |heard: &[f32]| db(rms(&heard[at(0.05)..at(0.5)]));
            ear.listen(0.05);
            e.play_keyed(1, "click", sent(1.0)).unwrap();
            let full = ear.listen(4.0);
            e.play_keyed(2, "click", sent(0.5)).unwrap();
            let half = ear.listen(4.0);
            let click_at = |heard: &[f32]| loudest(&heard[..at(0.02)]);
            assert!((click_at(&full) - click_at(&half)).abs() < 1e-4, "{mixer}");
            assert!(tail(&full) > -60.0, "{mixer}: {}", tail(&full));
            let down = tail(&full) - tail(&half);
            assert!((down - 6.02).abs() < 0.2, "{mixer}: half is {down} dB down");

            // Its own bus turned down takes its send down too: muted sfx
            // rings no hall.
            e.set_bus_volume(Bus::SFX, 0.0);
            ear.listen(0.1);
            e.play_keyed(3, "noise", sent(1.0)).unwrap();
            assert!(loudest(&ear.listen(0.5)) < 2e-3, "{mixer}: muted");
            // ...and back up, while it plays, brings it back.
            e.set_bus_volume(Bus::SFX, 1.0);
            e.steer_sends();
            ear.listen(0.3);
            let loud = db(rms(&ear.listen(0.3)));
            // A fade to nothing takes both.
            e.set_keyed_volume(3, 0.0, Duration::ZERO);
            std::thread::sleep(Duration::from_millis(20));
            e.steer_sends();
            ear.listen(2.5);
            let gone = db(rms(&ear.listen(0.2)));
            assert!(gone < loud - 30.0, "{mixer}: {loud} then {gone} dB");
            assert!(e.stop_keyed(3, Duration::ZERO));
        }
    }

    /// A placed sound's send falls half as fast as it does, so from far off
    /// more of it is the room; and stopping it stops both voices.
    #[test]
    fn a_far_sound_is_wetter_than_a_near_one() {
        use flint_core::Vec3;
        for (mut e, _, mixer) in both_mixers(PLACES, &[("noise", noise(4.0))]) {
            e.create_listener(Vec3::new(0.0, 0.0, 0.0)).unwrap();
            let hall = e.bus("hall").unwrap();
            let play = KeyedPlay {
                looping: true,
                send: Some(SendTo {
                    bus: hall,
                    volume: 0.5,
                }),
                ..Default::default()
            };
            let mut share = |key, metres: f32| {
                let at = Vec3::new(0.0, 0.0, -metres);
                e.play_keyed_at(key, "noise", at, (1.0, 25.0), 2.0, play)
                    .unwrap();
                let shot = e.oneshots.last().unwrap();
                let (send, there) = (shot.send.as_ref().unwrap(), shot.falloff);
                (send.level(), there.amplitude(metres))
            };
            let (near, near_dry) = share(1, 1.0);
            let (far, far_dry) = share(2, 13.0);
            assert!((near - 0.5).abs() < 1e-3 && near_dry == 1.0, "{mixer}");
            // -15 dB off, its send -7.5.
            assert!((db(far as f32 / 0.5) + 7.5).abs() < 0.1, "{mixer}: {far}");
            assert!(far as f32 / far_dry > 2.0 * near as f32, "{mixer}: wetter");
            assert!(e.stop_keyed(2, Duration::ZERO));
        }
    }

    #[test]
    fn a_space_is_kept_for_a_mixer_started_later_and_said_once_a_change() {
        let mut e = AudioEngine::silent();
        e.set_buses(&Buses::from_manifest(&PLACES.parse().unwrap(), "flint.toml").unwrap());
        e.set_bus_reverb_named("sfx", 0.25, Duration::from_secs(2))
            .unwrap();
        e.set_bus_echo(Bus::MUSIC, 7.0, Duration::ZERO);
        assert_eq!(e.bus_echo(Bus::MUSIC).unwrap().mix, 1.0, "clamped");
        assert!(e.set_bus_reverb_named("nope", 0.1, Duration::ZERO).is_err());
        assert!(e.set_bus_echo_named("nope", 0.1, Duration::ZERO).is_err());

        let link = Link::default();
        e.start_remote(link.clone());
        let spaces = |link: &Link| -> Vec<Command> {
            Reader::new(&link.take().batch)
                .filter(|c| matches!(c, Command::BusReverb { .. } | Command::BusEcho { .. }))
                .collect()
        };
        let opened = spaces(&link);
        assert_eq!(opened.len(), 5, "cave, hall, shore, sfx, music: {opened:?}");
        assert!(opened.contains(&Command::BusReverb {
            bus: Bus::SFX.code(),
            mix: 0.25,
            feedback: 0.85,
            damping: 0.3,
            tween: 0.0,
        }));
        assert!(opened.contains(&Command::BusEcho {
            bus: e.bus("shore").unwrap().code(),
            mix: 0.5,
            time: 0.5,
            feedback: 0.5,
            tween: 0.0,
        }));

        // Asked every frame, sent once, over its fade.
        for _ in 0..3 {
            e.set_bus_reverb_named("sfx", 0.6, Duration::from_secs(2))
                .unwrap();
        }
        assert_eq!(
            spaces(&link),
            [Command::BusReverb {
                bus: Bus::SFX.code(),
                mix: 0.6,
                feedback: 0.85,
                damping: 0.3,
                tween: 2.0,
            }]
        );
    }

    /// A send to a bus that isn't one is warned and plays dry.
    #[test]
    fn a_send_to_no_bus_is_no_send() {
        let mut e = AudioEngine::silent();
        assert_eq!(e.send_to("hall", 0.4), None);
        e.set_buses(&Buses::from_manifest(&PLACES.parse().unwrap(), "flint.toml").unwrap());
        let hall = e.bus("hall").unwrap();
        assert_eq!(
            e.send_to("hall", 0.4),
            Some(SendTo {
                bus: hall,
                volume: 0.4
            })
        );
        assert_eq!(e.send_to("hall", -1.0), None, "nothing to send");
    }
}
