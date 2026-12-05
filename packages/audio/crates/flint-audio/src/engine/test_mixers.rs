//! Both mixers, heard, for tests: the same engine calls rendered by kira
//! here ([`Local`] on a backend with no device) and by the browser's
//! worklet mixer, fed what the engine wrote down its link (#1218).

use super::backend::Unhosted;
use super::local::{Hosts, Local};
use super::{AudioEngine, Bus, KeyedPlay};
use crate::bus::Buses;
use crate::remote::Link;
use kira::backend::{Backend, Renderer};
use std::sync::{Arc, Mutex};

/// What both render at, in frames of [`QUANTUM`].
const RATE: u32 = 48_000;
const QUANTUM: usize = 128;

/// A kira backend with no device that hands the renderer back, so the main
/// thread's mixer can be rendered by hand.
pub(super) struct Capture(Arc<Mutex<Option<Renderer>>>);

impl Backend for Capture {
    type Settings = Arc<Mutex<Option<Renderer>>>;
    type Error = &'static str;
    fn setup(slot: Self::Settings, _: usize) -> Result<(Self, u32), Self::Error> {
        Ok((Self(slot), RATE))
    }
    fn start(&mut self, renderer: Renderer) -> Result<(), Self::Error> {
        *self.0.lock().unwrap() = Some(renderer);
        Ok(())
    }
}

impl Hosts for Capture {
    fn lend(
        _: &mut kira::AudioManager<Self>,
    ) -> Result<&mut dyn crate::clocked::ClockedMixer, Unhosted> {
        Err(Unhosted::Silent)
    }
}

/// Where an engine's mix is heard: kira here, or the browser's worklet
/// mixer fed what the engine wrote down its link.
pub(super) enum Ear {
    Here(Box<Renderer>),
    Worklet(Link, Box<flint_audio_worklet::Mixer>),
}

impl Ear {
    /// The left side of the next `quanta` renders, after handing the mixer
    /// what was sent.
    fn render(&mut self, quanta: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(quanta * QUANTUM);
        let mut buf = vec![0.0f32; QUANTUM * 2];
        for _ in 0..quanta {
            match self {
                Ear::Here(r) => {
                    r.on_start_processing();
                    r.process(&mut buf, 2);
                    out.extend(buf.chunks(2).map(|f| f[0]));
                }
                Ear::Worklet(link, mixer) => {
                    let sent = link.take();
                    for l in &sent.loads {
                        mixer.load_sound(l.id, l.sample_rate, l.channels, &l.samples);
                    }
                    mixer.apply(&sent.batch);
                    out.extend_from_slice(&mixer.render(QUANTUM)[..QUANTUM]);
                    assert_eq!(mixer.errors, 0);
                }
            }
        }
        out
    }

    /// The left side of the next `secs` seconds.
    pub(super) fn listen(&mut self, secs: f64) -> Vec<f32> {
        self.render((secs * RATE as f64 / QUANTUM as f64).ceil() as usize)
    }

    /// RMS of the left side over the last half of `quanta` renders.
    pub(super) fn loudness(&mut self, quanta: usize) -> f32 {
        let heard = self.render(quanta);
        let half = &heard[quanta / 2 * QUANTUM..];
        (half.iter().map(|s| s * s).sum::<f32>() / half.len() as f32).sqrt()
    }

    /// The worklet's report, landed on the link as the page lands it
    /// (#2068); kira here is measured where it plays.
    pub(super) fn report(&mut self) {
        if let Ear::Worklet(link, mixer) = self {
            let values = mixer.report().to_vec();
            link.receive_report(0.0, &values);
        }
    }

    /// Mix `quanta` renders and read the levels over them (#2068).
    pub(super) fn levels(&mut self, e: &mut AudioEngine, quanta: usize) {
        self.report();
        e.update_levels();
        self.loudness(quanta);
        self.report();
        e.update_levels();
    }
}

/// An engine with `manifest`'s buses and these sounds (mono, 44.1 kHz),
/// mixing on each mixer in turn.
pub(super) fn both_mixers(
    manifest: &str,
    sounds: &[(&str, Vec<f32>)],
) -> [(AudioEngine, Ear, &'static str); 2] {
    let make = || {
        let mut e = AudioEngine::silent();
        for (name, samples) in sounds {
            e.load_sound_from_samples(name, 44_100, &[samples]).unwrap();
        }
        e.set_buses(&Buses::from_manifest(&manifest.parse().unwrap(), "flint.toml").unwrap());
        e
    };
    let mut here = make();
    let slot = Arc::new(Mutex::new(None));
    let settings = kira::AudioManagerSettings::<Capture> {
        backend_settings: slot.clone(),
        ..Default::default()
    };
    here.install(Box::new(
        Local::<Capture>::open(settings, 20_000.0).unwrap(),
    ));
    let renderer = slot.lock().unwrap().take().unwrap();

    let mut there = make();
    let link = Link::default();
    there.start_remote(link.clone());
    let mixer = Box::new(flint_audio_worklet::Mixer::new(RATE).unwrap());
    [
        (here, Ear::Here(Box::new(renderer)), "main thread"),
        (there, Ear::Worklet(link, mixer), "worklet"),
    ]
}

pub(super) fn looping(bus: Bus, volume: f64) -> KeyedPlay {
    KeyedPlay {
        volume,
        looping: true,
        bus,
        ..Default::default()
    }
}

/// Decibels of an amplitude.
pub(super) fn db(amplitude: f32) -> f32 {
    20.0 * amplitude.max(1e-12).log10()
}

/// A second's 440 Hz tone.
pub(super) fn tone() -> Vec<f32> {
    (0..44_100)
        .map(|i| (i as f32 * 0.0627).sin() * 0.5)
        .collect()
}

/// A 3 kHz tone: an 800 Hz low-pass takes most of it.
pub(super) fn bright() -> Vec<f32> {
    (0..44_100)
        .map(|i| (i as f32 * 3000.0 * std::f32::consts::TAU / 44_100.0).sin() * 0.5)
        .collect()
}

/// Four milliseconds of 1 kHz, shaped so it starts and ends at nothing.
pub(super) fn click() -> Vec<f32> {
    let n = 176;
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let window = (t * std::f32::consts::PI).sin().powi(2);
            (i as f32 * 1000.0 * std::f32::consts::TAU / 44_100.0).sin() * window * 0.6
        })
        .collect()
}

/// `secs` of white noise, RMS about 0.06.
pub(super) fn noise(secs: f32) -> Vec<f32> {
    let mut x = 2_463_534_242u32;
    (0..(44_100.0 * secs) as usize)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x as f32 / u32::MAX as f32 - 0.5) * 0.2
        })
        .collect()
}
