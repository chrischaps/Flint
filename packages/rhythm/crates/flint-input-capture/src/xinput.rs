//! The capture thread's own pad read on Windows (#1848).
//!
//! On Windows gilrs sits on XInput (ADR 0011), and gilrs-core 0.6.7's
//! backend reads the pads on a thread of its own that sleeps 10 ms between
//! reads (`EVENT_THREAD_SLEEP_TIME`). Draining gilrs at 1 kHz only collects
//! what that thread found, so every stamp the capture made sat on gilrs's
//! 10 ms grid: a spread of ±5 ms on each judged pulse. So on Windows the
//! capture thread calls `XInputGetState` itself, at its own 1 kHz, the way
//! its rumble path already writes the motors past gilrs (ADR 0025), and
//! stamps each change on the read that saw it.
//!
//! [`PadFilter`] turns one read into the slice of gilrs's events the capture
//! loop reads, with the values gilrs's default filters would give them, so a
//! chart tuned on gilrs's numbers judges the same:
//! - a stick scaled as gilrs scales an `i16` axis, through gilrs's radial
//!   dead zone (XInput's own: 7849 of 32768 on the left stick, 8689 on the
//!   right), and a change under 0.01 dropped, as gilrs's jitter filter
//!   drops it;
//! - each trigger the button `LeftTrigger2` / `RightTrigger2`: pressed at
//!   0.75 (released at 0.65), its value through gilrs's trigger dead zone;
//! - each digital button's press. Releases and digital buttons' values are
//!   left out: the capture loop reads neither.
//!
//! Two of gilrs's rules are read more plainly. Its dead zone pairs one
//! axis's new value with the other axis's already-filtered one, and its
//! jitter filter compares a raw value with a filtered one; here both axes of
//! a stick come from one read and the jitter rule compares filtered values.
//! The two agree but at the dead zone's rim.
//!
//! #1847 reads the pad at the player's frame the same way, in
//! `flint-runtime`; when both have landed, this mapping folds into that one.
//!
//! Elsewhere, and in a build without the `gamepad` feature, [`XInputReader`]
//! is a stand-in that never opens, and the capture reads gilrs as before.

use crate::pad::{Axis, Button, EventType};

/// XInput's pads: user indices 0 to 3.
pub const PADS: usize = 4;

/// One pad as `XInputGetState` reports it: `XINPUT_GAMEPAD`'s fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RawPad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumb_lx: i16,
    pub thumb_ly: i16,
    pub thumb_rx: i16,
    pub thumb_ry: i16,
}

/// The gilrs events the capture loop acts on, by gilrs's names and with
/// gilrs's values. Both of the capture's sources speak it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PadChange {
    /// `EventType::AxisChanged`.
    Axis(Axis, f32),
    /// `EventType::ButtonPressed`.
    Pressed(Button),
    /// `EventType::ButtonChanged`: a trigger's pull, 0 to 1.
    Value(Button, f32),
}

impl PadChange {
    /// The change a gilrs event carries, if the capture reads that kind.
    pub fn from_gilrs(event: EventType) -> Option<Self> {
        match event {
            EventType::AxisChanged(axis, v, _) => Some(Self::Axis(axis, v)),
            EventType::ButtonPressed(button, _) => Some(Self::Pressed(button)),
            EventType::ButtonChanged(button, v, _) => Some(Self::Value(button, v)),
            _ => None,
        }
    }
}

/// The digital buttons in the order gilrs-core's XInput backend reports
/// them: `XINPUT_GAMEPAD_*` mask and gilrs's button.
const BUTTONS: [(u16, Button); 14] = [
    (0x0001, Button::DPadUp),
    (0x0002, Button::DPadDown),
    (0x0004, Button::DPadLeft),
    (0x0008, Button::DPadRight),
    (0x0010, Button::Start),
    (0x0020, Button::Select),
    (0x0040, Button::LeftThumb),
    (0x0080, Button::RightThumb),
    (0x0100, Button::LeftTrigger),
    (0x0200, Button::RightTrigger),
    (0x1000, Button::South),
    (0x2000, Button::East),
    (0x4000, Button::West),
    (0x8000, Button::North),
];

const TRIGGERS: [Button; 2] = [Button::LeftTrigger2, Button::RightTrigger2];
const AXES: [Axis; 4] = [
    Axis::LeftStickX,
    Axis::LeftStickY,
    Axis::RightStickX,
    Axis::RightStickY,
];

/// gilrs's defaults (`GilrsBuilder`'s `axis_to_btn_pressed` / `_released`).
const TRIGGER_PRESSED: f32 = 0.75;
const TRIGGER_RELEASED: f32 = 0.65;
/// gilrs's `Jitter::new()`.
const JITTER: f32 = 0.01;
/// `XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE`, `_RIGHT_THUMB_DEADZONE` and
/// `XINPUT_GAMEPAD_TRIGGER_THRESHOLD`, the dead zones gilrs-core gives gilrs.
const LEFT_THUMB_DEADZONE: u32 = 7849;
const RIGHT_THUMB_DEADZONE: u32 = 8689;
const TRIGGER_THRESHOLD: u32 = 30;

/// gilrs's `Gamepad::deadzone` for an axis whose raw range is `range`.
fn deadzone_of(units: u32, range: f32) -> f32 {
    units as f32 / range * 2.0
}

/// gilrs's `axis_value` for an `i16` axis: the range is odd, so it is
/// widened by one and the raw centre maps to 0. XInput's Y is not reversed.
fn stick_value(raw: i16) -> f32 {
    let range = i16::MAX as f32 - i16::MIN as f32 + 1.0;
    let val = raw as f32 - i16::MIN as f32 + 1.0;
    (val / range * 2.0 - 1.0).clamp(-1.0, 1.0)
}

/// gilrs's `btn_value` for a `u8` trigger.
fn trigger_value(raw: u8) -> f32 {
    (raw as f32 / u8::MAX as f32).clamp(0.0, 1.0)
}

/// gilrs's filter `apply_deadzone`: radial, rescaled so the rim reads 1.
fn gilrs_deadzone(x: f32, y: f32, threshold: f32) -> (f32, f32) {
    let magnitude = (x * x + y * y).sqrt().clamp(0.0, 1.0);
    if magnitude <= threshold {
        (0.0, 0.0)
    } else {
        let norm = ((magnitude - threshold) / (1.0 - threshold)) / magnitude;
        (x * norm, y * norm)
    }
}

/// Whether gilrs would send `new` for an axis that last sent `old`.
fn axis_moved(new: f32, old: f32) -> bool {
    if new == 0.0 {
        old != 0.0
    } else {
        (new - old).abs() >= JITTER
    }
}

/// One pad's reads turned into changes: what it has sent so far.
#[derive(Debug, Clone, Copy, Default)]
pub struct PadFilter {
    buttons: u16,
    triggers_down: [bool; 2],
    /// Each trigger's value as last sent.
    triggers: [f32; 2],
    /// Each axis's value as last sent: LX, LY, RX, RY.
    axes: [f32; 4],
}

impl PadFilter {
    /// Push what changed since the last read, in gilrs-core's order:
    /// triggers, sticks, buttons.
    pub fn read(&mut self, raw: &RawPad, out: &mut Vec<PadChange>) {
        let trigger_dz = deadzone_of(TRIGGER_THRESHOLD, u8::MAX as f32);
        for (slot, pull) in [raw.left_trigger, raw.right_trigger]
            .into_iter()
            .enumerate()
        {
            let button = TRIGGERS[slot];
            let v = trigger_value(pull);
            if v >= TRIGGER_PRESSED && !self.triggers_down[slot] {
                self.triggers_down[slot] = true;
                out.push(PadChange::Pressed(button));
            } else if v <= TRIGGER_RELEASED && self.triggers_down[slot] {
                self.triggers_down[slot] = false;
            }
            let value = gilrs_deadzone(v, 0.0, trigger_dz).0;
            if value != self.triggers[slot] {
                self.triggers[slot] = value;
                out.push(PadChange::Value(button, value));
            }
        }

        let stick_range = i16::MAX as f32 - i16::MIN as f32;
        let sticks = [
            (raw.thumb_lx, raw.thumb_ly, LEFT_THUMB_DEADZONE),
            (raw.thumb_rx, raw.thumb_ry, RIGHT_THUMB_DEADZONE),
        ];
        for (stick, (rx, ry, dz)) in sticks.into_iter().enumerate() {
            let (x, y) = gilrs_deadzone(
                stick_value(rx),
                stick_value(ry),
                deadzone_of(dz, stick_range),
            );
            for (i, v) in [(stick * 2, x), (stick * 2 + 1, y)] {
                if axis_moved(v, self.axes[i]) {
                    self.axes[i] = v;
                    out.push(PadChange::Axis(AXES[i], v));
                }
            }
        }

        let went_down = raw.buttons & !self.buttons;
        for (mask, button) in BUTTONS {
            if went_down & mask != 0 {
                out.push(PadChange::Pressed(button));
            }
        }
        self.buttons = raw.buttons;
    }
}

pub use reader::XInputReader;

#[cfg(all(windows, feature = "gamepad"))]
mod reader {
    use super::{PadChange, PadFilter, RawPad, PADS};
    use rusty_xinput::{XInputHandle, XInputUsageError};

    /// How many reads go by between looks at an empty slot: an empty slot's
    /// `XInputGetState` is the slow one, so at 1 kHz it is asked once a
    /// second (gilrs-core asks every hundredth 10 ms read, the same second).
    const RECHECK_EMPTY: u64 = 1000;

    /// `XInputGetState` on every connected pad, once a call.
    pub struct XInputReader {
        handle: XInputHandle,
        connected: [bool; PADS],
        /// Each pad's last `dwPacketNumber`: unchanged means nothing moved.
        packets: [Option<u32>; PADS],
        filters: [PadFilter; PADS],
        reads: u64,
        warned: bool,
    }

    impl XInputReader {
        /// Load XInput (the DLL gilrs-core loads). `Err` says why not.
        pub fn open() -> Result<Self, String> {
            let handle = XInputHandle::load_default().map_err(|e| format!("{e:?}"))?;
            Ok(Self {
                handle,
                connected: [true; PADS],
                packets: [None; PADS],
                filters: [PadFilter::default(); PADS],
                reads: 0,
                warned: false,
            })
        }

        /// Read every connected pad now and push what changed, pad by pad.
        pub fn read(&mut self, out: &mut Vec<PadChange>) {
            let look_at_empty = self.reads.is_multiple_of(RECHECK_EMPTY);
            self.reads = self.reads.wrapping_add(1);
            for id in 0..PADS {
                if !self.connected[id] && !look_at_empty {
                    continue;
                }
                match self.handle.get_state(id as u32) {
                    Ok(state) => {
                        self.connected[id] = true;
                        let packet = state.raw.dwPacketNumber;
                        if self.packets[id] == Some(packet) {
                            continue;
                        }
                        self.packets[id] = Some(packet);
                        let pad = state.raw.Gamepad;
                        let raw = RawPad {
                            buttons: pad.wButtons,
                            left_trigger: pad.bLeftTrigger,
                            right_trigger: pad.bRightTrigger,
                            thumb_lx: pad.sThumbLX,
                            thumb_ly: pad.sThumbLY,
                            thumb_rx: pad.sThumbRX,
                            thumb_ry: pad.sThumbRY,
                        };
                        self.filters[id].read(&raw, out);
                    }
                    Err(XInputUsageError::DeviceNotConnected) => {
                        if self.connected[id] {
                            // A pad plugged in later starts from rest, as
                            // gilrs-core's zeroed state does.
                            self.connected[id] = false;
                            self.packets[id] = None;
                            self.filters[id] = PadFilter::default();
                        }
                    }
                    Err(e) => {
                        if !self.warned {
                            self.warned = true;
                            tracing::warn!("XInputGetState failed on pad {id}: {e:?}");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(all(windows, feature = "gamepad")))]
mod reader {
    use super::PadChange;

    /// No direct read here: gilrs is read instead. No value exists.
    pub enum XInputReader {}

    impl XInputReader {
        pub fn open() -> Result<Self, String> {
            Err("the direct pad read is XInput's, on Windows only".into())
        }

        pub fn read(&mut self, _out: &mut Vec<PadChange>) {
            match *self {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(filter: &mut PadFilter, raw: RawPad) -> Vec<PadChange> {
        let mut out = Vec::new();
        filter.read(&raw, &mut out);
        out
    }

    #[test]
    fn a_resting_stick_inside_the_dead_zone_sends_nothing() {
        let mut f = PadFilter::default();
        // (x, -x/2) stays under the left stick's 7849 up to |x| = 7020.
        for wobble in [-3000i16, 1200, 7000, -6900] {
            let raw = RawPad {
                thumb_lx: wobble,
                thumb_ly: -wobble / 2,
                thumb_rx: wobble,
                ..RawPad::default()
            };
            assert!(read(&mut f, raw).is_empty(), "{wobble}");
        }
    }

    #[test]
    fn a_stick_reads_as_gilrs_scales_it() {
        let mut f = PadFilter::default();
        let full = read(
            &mut f,
            RawPad {
                thumb_lx: i16::MAX,
                ..RawPad::default()
            },
        );
        assert_eq!(full, vec![PadChange::Axis(Axis::LeftStickX, 1.0)]);
        // Half deflection, through gilrs's rescaled radial dead zone.
        let dz = deadzone_of(LEFT_THUMB_DEADZONE, 65535.0);
        let half = read(
            &mut f,
            RawPad {
                thumb_lx: 16384,
                ..RawPad::default()
            },
        );
        let expect = (stick_value(16384) - dz) / (1.0 - dz);
        match half[..] {
            [PadChange::Axis(Axis::LeftStickX, v)] => assert!((v - expect).abs() < 1e-6),
            ref other => panic!("{other:?}"),
        }
        // Back to rest: one zero, then silence.
        assert_eq!(
            read(&mut f, RawPad::default()),
            vec![PadChange::Axis(Axis::LeftStickX, 0.0)]
        );
        assert!(read(&mut f, RawPad::default()).is_empty());
    }

    #[test]
    fn a_change_under_the_jitter_step_is_dropped() {
        let mut f = PadFilter::default();
        let at = |x: i16| RawPad {
            thumb_rx: x,
            ..RawPad::default()
        };
        assert_eq!(read(&mut f, at(20000)).len(), 1);
        assert!(read(&mut f, at(20050)).is_empty());
        assert_eq!(read(&mut f, at(21000)).len(), 1);
    }

    #[test]
    fn a_trigger_presses_at_three_quarters_and_rearms_below_the_release() {
        let mut f = PadFilter::default();
        let pull = |rt: u8| RawPad {
            right_trigger: rt,
            ..RawPad::default()
        };
        // Inside the trigger's dead zone: nothing at all.
        assert!(read(&mut f, pull(20)).is_empty());
        let half = read(&mut f, pull(128));
        assert!(matches!(
            half[..],
            [PadChange::Value(Button::RightTrigger2, _)]
        ));
        let full = read(&mut f, pull(255));
        assert_eq!(
            full,
            vec![
                PadChange::Pressed(Button::RightTrigger2),
                PadChange::Value(Button::RightTrigger2, 1.0)
            ]
        );
        // Held between the release and press levels: no second press.
        let held = read(&mut f, pull(180));
        assert!(!held.contains(&PadChange::Pressed(Button::RightTrigger2)));
        read(&mut f, pull(100));
        assert!(read(&mut f, pull(230)).contains(&PadChange::Pressed(Button::RightTrigger2)));
    }

    #[test]
    fn a_button_sends_its_press_once() {
        let mut f = PadFilter::default();
        let a = RawPad {
            buttons: 0x1000,
            ..RawPad::default()
        };
        assert_eq!(read(&mut f, a), vec![PadChange::Pressed(Button::South)]);
        assert!(read(&mut f, a).is_empty());
        assert!(read(&mut f, RawPad::default()).is_empty());
        assert_eq!(read(&mut f, a), vec![PadChange::Pressed(Button::South)]);
    }
}
