//! The pads read at the frame's own poll (#1847), not on gilrs's thread.
//!
//! On Windows gilrs reads XInput on a thread of its own that sleeps 10 ms
//! between reads (gilrs-core 0.6.7's `EVENT_THREAD_SLEEP_TIME`), and the
//! frame drains what that thread found. So a stick change waits for the
//! thread's next read before any frame can see it: 4.5 ms on average and up
//! to 10, at every frame rate (#1821's model). Here the frame reads the pad
//! itself, with `XInputGetState`, as rumble already writes the motors past
//! gilrs (ADR 0025).
//!
//! gilrs keeps what it does well: which pads are connected, their names, and
//! every other platform. While the frame reads a pad, the frame's read is the
//! only source of its buttons and axes: the player drops gilrs's button and
//! axis events, so nothing arrives twice.
//!
//! [`PadReader`] turns a read into the events gilrs would have sent, in the
//! order it sends them and with the values its default filters give, so a
//! game tuned on gilrs feels the same:
//! - sticks scaled as gilrs scales an `i16` axis, through its radial dead
//!   zone (XInput's own: 7849 of 32768 on the left stick, 8689 on the right);
//! - a change under 0.01 dropped, as gilrs's jitter filter drops it;
//! - each trigger a button, `LeftTrigger2` / `RightTrigger2`: pressed at 0.75,
//!   released at 0.65, its value through gilrs's trigger dead zone;
//! - the other buttons pressed or released, each with a value of 1 or 0.
//!
//! Two of gilrs's rules are read more plainly. Its dead zone pairs one axis's
//! new value with the other axis's filtered old one, and its jitter filter
//! compares a raw value with a filtered one; here both axes of a stick come
//! from one read and the jitter rule compares filtered values. The two agree
//! but at the dead zone's rim.
//!
//! A read once a frame can miss a tap shorter than the frame, which gilrs's
//! 10 ms reads catch. So the player tells the reader of each press gilrs
//! reported ([`PadReader::heard_press`]), and a press gilrs heard that no
//! read saw is played as a whole tap on the frame gilrs reports it, which is
//! when the frame would have heard it before.

use web_time::{Duration, Instant};

/// XInput's pads: user indices 0 to 3, which are gilrs's `GamepadId`s.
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

/// What a read found changed, named as gilrs names its `Button`s and `Axis`es.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PadEvent {
    Pressed(&'static str),
    Released(&'static str),
    /// A button's value, 0 to 1 (a trigger's pull).
    Value(&'static str, f32),
    Axis(&'static str, f32),
}

/// The digital buttons in the order gilrs-core's XInput backend reports
/// them: `XINPUT_GAMEPAD_*` mask and gilrs's name.
const BUTTONS: [(u16, &str); 14] = [
    (0x0001, "DPadUp"),
    (0x0002, "DPadDown"),
    (0x0004, "DPadLeft"),
    (0x0008, "DPadRight"),
    (0x0010, "Start"),
    (0x0020, "Select"),
    (0x0040, "LeftThumb"),
    (0x0080, "RightThumb"),
    (0x0100, "LeftTrigger"),
    (0x0200, "RightTrigger"),
    (0x1000, "South"),
    (0x2000, "East"),
    (0x4000, "West"),
    (0x8000, "North"),
];

const TRIGGERS: [&str; 2] = ["LeftTrigger2", "RightTrigger2"];
const AXES: [&str; 4] = ["LeftStickX", "LeftStickY", "RightStickX", "RightStickY"];

/// A tap's slot in the guard's counts: the buttons, then the triggers.
const TAP_SLOTS: usize = BUTTONS.len() + TRIGGERS.len();

/// gilrs's defaults (`GilrsBuilder`'s `axis_to_btn_pressed` / `_released`).
const TRIGGER_PRESSED: f32 = 0.75;
const TRIGGER_RELEASED: f32 = 0.65;
/// gilrs's `Jitter::new()`.
const JITTER: f32 = 0.01;
/// `XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE`, `_RIGHT_THUMB_DEADZONE`,
/// `XINPUT_GAMEPAD_TRIGGER_THRESHOLD`.
const LEFT_THUMB_DEADZONE: u32 = 7849;
const RIGHT_THUMB_DEADZONE: u32 = 8689;
const TRIGGER_THRESHOLD: u32 = 30;

/// How long after a read saw a button let go before a press gilrs never
/// reported is given up on: gilrs's thread reads every 10 to 11 ms, so by
/// then it has reported every press it caught.
const CATCH_UP: Duration = Duration::from_millis(50);

/// gilrs's `Gamepad::deadzone` for an axis of `range` raw units.
fn deadzone_of(units: u32, range: f32) -> f32 {
    units as f32 / range * 2.0
}

/// gilrs's `axis_value` for an `i16` axis: its range is odd, so it is
/// widened by one and the raw centre maps to 0.
fn stick_value(raw: i16) -> f32 {
    let mut range = i16::MAX as f32 - i16::MIN as f32;
    let mut val = raw as f32 - i16::MIN as f32;
    range += 1.0;
    val += 1.0;
    (val / range * 2.0 - 1.0).clamp(-1.0, 1.0)
}

/// gilrs's `btn_value` for a `u8` trigger.
fn trigger_value(raw: u8) -> f32 {
    (raw as f32 / u8::MAX as f32).clamp(0.0, 1.0)
}

/// gilrs's `apply_deadzone`: radial, and rescaled so the rim still reads 1.
fn apply_deadzone(x: f32, y: f32, threshold: f32) -> (f32, f32) {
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

/// One pad as the frame has reported it.
#[derive(Debug, Clone, Copy)]
struct PadState {
    buttons: u16,
    triggers_down: [bool; 2],
    /// Each trigger's value as last sent.
    triggers: [f32; 2],
    /// Each axis's value as last sent: LX, LY, RX, RY.
    axes: [f32; 4],
    /// Presses gilrs reported, and presses a read saw, by tap slot.
    heard: [u32; TAP_SLOTS],
    seen: [u32; TAP_SLOTS],
    /// When a read last saw the slot let go.
    let_go: [Option<Instant>; TAP_SLOTS],
}

impl Default for PadState {
    fn default() -> Self {
        Self {
            buttons: 0,
            triggers_down: [false; 2],
            triggers: [0.0; 2],
            axes: [0.0; 4],
            heard: [0; TAP_SLOTS],
            seen: [0; TAP_SLOTS],
            let_go: [None; TAP_SLOTS],
        }
    }
}

impl PadState {
    fn down(&self, slot: usize) -> bool {
        match slot.checked_sub(BUTTONS.len()) {
            None => self.buttons & BUTTONS[slot].0 != 0,
            Some(t) => self.triggers_down[t],
        }
    }

    fn name(slot: usize) -> &'static str {
        match slot.checked_sub(BUTTONS.len()) {
            None => BUTTONS[slot].1,
            Some(t) => TRIGGERS[t],
        }
    }

    /// A read saw `slot` go down (`true`) or let go.
    fn edge(&mut self, slot: usize, down: bool, now: Instant) {
        if down {
            self.seen[slot] = self.seen[slot].wrapping_add(1);
            self.let_go[slot] = None;
        } else {
            self.let_go[slot] = Some(now);
        }
    }

    /// The value a trigger's button has now: what was last sent.
    fn value(&self, slot: usize) -> f32 {
        match slot.checked_sub(BUTTONS.len()) {
            None => 0.0,
            Some(t) => self.triggers[t],
        }
    }
}

/// Turns each frame's reads into gilrs's events, pad by pad: see the module.
#[derive(Debug, Clone, Default)]
pub struct PadReader {
    pads: [PadState; PADS],
}

impl PadReader {
    pub fn new() -> Self {
        Self::default()
    }

    /// gilrs reported `button` pressed on `pad`: a press the frame's read
    /// may have missed. Call it for each of the frame's `ButtonPressed`
    /// events before [`PadReader::read`]. Other names are ignored.
    pub fn heard_press(&mut self, pad: usize, button: &str) {
        let Some(state) = self.pads.get_mut(pad) else {
            return;
        };
        if let Some(slot) = (0..TAP_SLOTS).find(|&s| PadState::name(s) == button) {
            state.heard[slot] = state.heard[slot].wrapping_add(1);
        }
    }

    /// The frame read `raw` on `pad` at `now`: push what changed since the
    /// last read onto `out`, in gilrs's order, then any tap gilrs heard that
    /// no read saw.
    pub fn read(&mut self, pad: usize, raw: &RawPad, now: Instant, out: &mut Vec<PadEvent>) {
        let Some(state) = self.pads.get_mut(pad) else {
            return;
        };

        let trigger_dz = deadzone_of(TRIGGER_THRESHOLD, u8::MAX as f32);
        for (t, raw) in [raw.left_trigger, raw.right_trigger]
            .into_iter()
            .enumerate()
        {
            let value = trigger_value(raw);
            let name = TRIGGERS[t];
            let slot = BUTTONS.len() + t;
            if value >= TRIGGER_PRESSED && !state.triggers_down[t] {
                state.triggers_down[t] = true;
                state.edge(slot, true, now);
                out.push(PadEvent::Pressed(name));
            } else if value <= TRIGGER_RELEASED && state.triggers_down[t] {
                state.triggers_down[t] = false;
                state.edge(slot, false, now);
                out.push(PadEvent::Released(name));
            }
            let value = apply_deadzone(value, 0.0, trigger_dz).0;
            if value != state.triggers[t] {
                state.triggers[t] = value;
                out.push(PadEvent::Value(name, value));
            }
        }

        let range = u16::MAX as f32;
        let sticks = [
            (raw.thumb_lx, raw.thumb_ly, LEFT_THUMB_DEADZONE),
            (raw.thumb_rx, raw.thumb_ry, RIGHT_THUMB_DEADZONE),
        ];
        for (s, (x, y, units)) in sticks.into_iter().enumerate() {
            let (x, y) = apply_deadzone(stick_value(x), stick_value(y), deadzone_of(units, range));
            for (a, value) in [(2 * s, x), (2 * s + 1, y)] {
                if axis_moved(value, state.axes[a]) {
                    state.axes[a] = value;
                    out.push(PadEvent::Axis(AXES[a], value));
                }
            }
        }

        for (slot, &(mask, name)) in BUTTONS.iter().enumerate() {
            let down = raw.buttons & mask != 0;
            if down == (state.buttons & mask != 0) {
                continue;
            }
            state.edge(slot, down, now);
            if down {
                out.push(PadEvent::Pressed(name));
                out.push(PadEvent::Value(name, 1.0));
            } else {
                out.push(PadEvent::Released(name));
                out.push(PadEvent::Value(name, 0.0));
            }
        }
        state.buttons = raw.buttons;

        // gilrs's thread heard a press between two of the frame's reads
        for slot in 0..TAP_SLOTS {
            if state.heard[slot] == state.seen[slot] {
                continue;
            }
            if state.heard[slot].wrapping_sub(state.seen[slot]) < u32::MAX / 2 {
                // more presses heard than seen: a whole tap no read caught,
                // unless the slot is down now and this read saw it go down
                if !state.down(slot) {
                    let name = PadState::name(slot);
                    out.push(PadEvent::Pressed(name));
                    out.push(PadEvent::Value(name, 1.0));
                    out.push(PadEvent::Released(name));
                    out.push(PadEvent::Value(name, state.value(slot)));
                }
                state.seen[slot] = state.heard[slot];
            } else if state.let_go[slot]
                .is_some_and(|at| now.saturating_duration_since(at) >= CATCH_UP)
            {
                // a press a read saw and gilrs never will: its thread missed it
                state.heard[slot] = state.seen[slot];
            }
        }
    }

    /// Start `pad` over, as gilrs's thread starts a pad (all released, the
    /// sticks centred): it was disconnected, or the pads change hands.
    pub fn forget(&mut self, pad: usize) {
        if let Some(state) = self.pads.get_mut(pad) {
            *state = PadState::default();
        }
    }

    /// [`PadReader::forget`] every pad.
    pub fn forget_all(&mut self) {
        self.pads = Default::default();
    }

    /// `pad`'s sticks as last sent: (gilrs's axis name, value).
    pub fn sticks(&self, pad: usize) -> [(&'static str, f32); 4] {
        let axes = self.pads.get(pad).map(|p| p.axes).unwrap_or_default();
        std::array::from_fn(|a| (AXES[a], axes[a]))
    }
}

/// XInput itself, loaded once: `None` off Windows, in a build without the
/// `gamepad` feature, or where no XInput DLL loads.
pub struct XInput {
    #[cfg(all(windows, feature = "gamepad"))]
    handle: rusty_xinput::XInputHandle,
    #[cfg(not(all(windows, feature = "gamepad")))]
    never: std::convert::Infallible,
}

impl XInput {
    #[cfg(all(windows, feature = "gamepad"))]
    pub fn load() -> Option<Self> {
        rusty_xinput::XInputHandle::load_default()
            .ok()
            .map(|handle| Self { handle })
    }

    #[cfg(not(all(windows, feature = "gamepad")))]
    pub fn load() -> Option<Self> {
        None
    }

    /// `pad`'s state now, or `None` when it isn't connected. Ask only the
    /// pads gilrs says are connected: XInput is slow to say a pad isn't
    /// there, which is why gilrs asks of an empty index once a second.
    #[cfg(all(windows, feature = "gamepad"))]
    pub fn read(&self, pad: u32) -> Option<RawPad> {
        let state = self.handle.get_state(pad).ok()?;
        let g = state.raw.Gamepad;
        Some(RawPad {
            buttons: g.wButtons,
            left_trigger: g.bLeftTrigger,
            right_trigger: g.bRightTrigger,
            thumb_lx: g.sThumbLX,
            thumb_ly: g.sThumbLY,
            thumb_rx: g.sThumbRX,
            thumb_ry: g.sThumbRY,
        })
    }

    #[cfg(not(all(windows, feature = "gamepad")))]
    pub fn read(&self, _pad: u32) -> Option<RawPad> {
        match self.never {}
    }

    /// `pad`'s XInput packet number now, which moves on each change the pad
    /// reports: for measuring, not for play.
    #[cfg(all(windows, feature = "gamepad"))]
    pub fn packet(&self, pad: u32) -> Option<u32> {
        Some(self.handle.get_state(pad).ok()?.raw.dwPacketNumber)
    }

    #[cfg(not(all(windows, feature = "gamepad")))]
    pub fn packet(&self, _pad: u32) -> Option<u32> {
        match self.never {}
    }
}

/// The frame's own read of the pads: XInput and the reader of its states.
/// `None` where there is no XInput, and gilrs's events are played as they
/// come.
pub struct FrameRead {
    pub xinput: XInput,
    pub reader: PadReader,
}

impl FrameRead {
    pub fn open() -> Option<Self> {
        Some(Self {
            xinput: XInput::load()?,
            reader: PadReader::new(),
        })
    }

    /// Read `pad` and push what changed onto `out`. A pad XInput doesn't
    /// find adds nothing: gilrs's thread will say it went.
    pub fn read(&mut self, pad: u32, now: Instant, out: &mut Vec<PadEvent>) {
        if let Some(raw) = self.xinput.read(pad) {
            self.reader.read(pad as usize, &raw, now, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(reader: &mut PadReader, raw: RawPad, ms: u64, start: Instant) -> Vec<PadEvent> {
        let mut out = Vec::new();
        reader.read(0, &raw, start + Duration::from_millis(ms), &mut out);
        out
    }

    #[test]
    fn a_centred_pad_says_nothing() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        assert!(read(&mut reader, RawPad::default(), 0, t).is_empty());
        assert!(read(&mut reader, RawPad::default(), 16, t).is_empty());
        assert_eq!(stick_value(0), 2.0 / 65536.0 - 0.0, "gilrs's centre");
    }

    /// gilrs's scale and dead zone: the left stick's 7849 of 32767 is
    /// 0.2395 of the push, and the rim still reads 1.
    #[test]
    fn a_stick_reads_as_gilrs_scales_it() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let within = RawPad {
            thumb_lx: 7000,
            ..Default::default()
        };
        assert!(
            read(&mut reader, within, 0, t).is_empty(),
            "inside the dead zone"
        );
        let full = RawPad {
            thumb_lx: i16::MAX,
            thumb_ly: 0,
            ..Default::default()
        };
        let events = read(&mut reader, full, 16, t);
        assert_eq!(events.len(), 1, "{events:?}");
        let PadEvent::Axis("LeftStickX", x) = events[0] else {
            panic!("{events:?}");
        };
        assert!((x - 1.0).abs() < 1e-4, "{x}");
        let half = RawPad {
            thumb_lx: 0,
            thumb_ly: i16::MIN / 2,
            ..Default::default()
        };
        let events = read(&mut reader, half, 32, t);
        let dz = deadzone_of(LEFT_THUMB_DEADZONE, u16::MAX as f32);
        let want = -((0.5 - dz) / (1.0 - dz));
        assert!(
            matches!(events[0], PadEvent::Axis("LeftStickX", x) if x.abs() < 1e-4),
            "the centre's 1/32768, scaled: {events:?}"
        );
        let PadEvent::Axis("LeftStickY", y) = events[1] else {
            panic!("{events:?}");
        };
        assert!((y - want).abs() < 1e-3, "{y} against {want}");
    }

    #[test]
    fn a_stick_that_barely_moves_is_not_sent() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let at = |x| RawPad {
            thumb_rx: x,
            ..Default::default()
        };
        assert_eq!(read(&mut reader, at(20000), 0, t).len(), 1);
        assert!(read(&mut reader, at(20100), 16, t).is_empty(), "under 0.01");
        assert_eq!(read(&mut reader, at(21000), 32, t).len(), 1);
        assert_eq!(
            read(&mut reader, at(0), 48, t),
            vec![PadEvent::Axis("RightStickX", 0.0)]
        );
    }

    #[test]
    fn a_button_is_pressed_then_let_go_with_its_values() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let a = RawPad {
            buttons: 0x1000,
            ..Default::default()
        };
        assert_eq!(
            read(&mut reader, a, 0, t),
            vec![PadEvent::Pressed("South"), PadEvent::Value("South", 1.0)]
        );
        assert!(read(&mut reader, a, 16, t).is_empty(), "held");
        assert_eq!(
            read(&mut reader, RawPad::default(), 32, t),
            vec![PadEvent::Released("South"), PadEvent::Value("South", 0.0)]
        );
    }

    /// gilrs's 0.75 / 0.65 hysteresis, and its trigger dead zone on the value.
    #[test]
    fn a_trigger_presses_at_three_quarters_and_lets_go_at_two_thirds() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let pull = |v| RawPad {
            right_trigger: v,
            ..Default::default()
        };
        assert!(
            read(&mut reader, pull(40), 0, t).is_empty(),
            "inside the dead zone"
        );
        let events = read(&mut reader, pull(150), 16, t);
        assert!(matches!(events[..], [PadEvent::Value("RightTrigger2", v)] if v > 0.0));
        let events = read(&mut reader, pull(200), 32, t);
        assert_eq!(events[0], PadEvent::Pressed("RightTrigger2"));
        assert!(matches!(events[1], PadEvent::Value("RightTrigger2", _)));
        let events = read(&mut reader, pull(180), 48, t);
        assert!(
            matches!(events[..], [PadEvent::Value("RightTrigger2", _)]),
            "0.71 still holds it: {events:?}"
        );
        let events = read(&mut reader, pull(0), 64, t);
        assert_eq!(events[0], PadEvent::Released("RightTrigger2"));
        assert_eq!(events[1], PadEvent::Value("RightTrigger2", 0.0));
    }

    #[test]
    fn events_come_in_gilrs_s_order() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let all = RawPad {
            buttons: 0x1001,
            left_trigger: 255,
            right_trigger: 0,
            thumb_lx: i16::MAX,
            thumb_ly: 0,
            thumb_rx: 0,
            thumb_ry: i16::MIN,
        };
        let names: Vec<_> = read(&mut reader, all, 0, t)
            .into_iter()
            .map(|e| match e {
                PadEvent::Pressed(n) => format!("+{n}"),
                PadEvent::Released(n) => format!("-{n}"),
                PadEvent::Value(n, _) => format!("={n}"),
                PadEvent::Axis(n, _) => format!("~{n}"),
            })
            .collect();
        assert_eq!(
            names,
            [
                "+LeftTrigger2",
                "=LeftTrigger2",
                "~LeftStickX",
                "~RightStickY",
                "+DPadUp",
                "=DPadUp",
                "+South",
                "=South",
            ]
        );
    }

    /// A tap between two reads, which gilrs's thread caught: played whole on
    /// the frame gilrs reports it.
    #[test]
    fn a_tap_between_two_reads_is_played_when_gilrs_reports_it() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        assert!(read(&mut reader, RawPad::default(), 0, t).is_empty());
        reader.heard_press(0, "East");
        assert_eq!(
            read(&mut reader, RawPad::default(), 33, t),
            vec![
                PadEvent::Pressed("East"),
                PadEvent::Value("East", 1.0),
                PadEvent::Released("East"),
                PadEvent::Value("East", 0.0),
            ]
        );
        assert!(
            read(&mut reader, RawPad::default(), 66, t).is_empty(),
            "once"
        );
    }

    /// The usual order: the read sees the press first, gilrs reports it a
    /// frame later, and nothing is played twice.
    #[test]
    fn a_press_the_read_saw_first_is_not_played_again() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let b = RawPad {
            buttons: 0x2000,
            ..Default::default()
        };
        assert_eq!(read(&mut reader, b, 0, t).len(), 2);
        reader.heard_press(0, "East");
        assert!(read(&mut reader, b, 16, t).is_empty());
        assert_eq!(read(&mut reader, RawPad::default(), 32, t).len(), 2);
        assert!(read(&mut reader, RawPad::default(), 48, t).is_empty());
        // and a press seen by the read, held, then reported in the same frame
        assert_eq!(read(&mut reader, b, 64, t).len(), 2);
        reader.heard_press(0, "East");
        assert!(read(&mut reader, b, 80, t).is_empty());
    }

    /// A press only the read caught (shorter than gilrs's 10 ms gap): once
    /// gilrs has had time to report it and hasn't, the counts agree again,
    /// so its next missed tap still plays.
    #[test]
    fn a_press_gilrs_never_reports_is_given_up_on() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let x = RawPad {
            buttons: 0x4000,
            ..Default::default()
        };
        assert_eq!(read(&mut reader, x, 0, t).len(), 2);
        assert_eq!(read(&mut reader, RawPad::default(), 16, t).len(), 2);
        assert!(read(&mut reader, RawPad::default(), 32, t).is_empty());
        assert!(
            read(&mut reader, RawPad::default(), 80, t).is_empty(),
            "64 ms on: given up"
        );
        reader.heard_press(0, "West");
        assert_eq!(
            read(&mut reader, RawPad::default(), 96, t).len(),
            4,
            "the next tap plays"
        );
    }

    #[test]
    fn a_trigger_tap_between_reads_keeps_the_value_it_rests_at() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let rest = RawPad {
            left_trigger: 120,
            ..Default::default()
        };
        let events = read(&mut reader, rest, 0, t);
        let PadEvent::Value(_, resting) = events[0] else {
            panic!("{events:?}");
        };
        reader.heard_press(0, "LeftTrigger2");
        let events = read(&mut reader, rest, 16, t);
        assert_eq!(events.len(), 4);
        assert_eq!(events[3], PadEvent::Value("LeftTrigger2", resting));
    }

    #[test]
    fn a_forgotten_pad_starts_over() {
        let mut reader = PadReader::new();
        let t = Instant::now();
        let held = RawPad {
            buttons: 0x1000,
            thumb_lx: i16::MAX,
            ..Default::default()
        };
        assert_eq!(read(&mut reader, held, 0, t).len(), 3);
        assert_eq!(reader.sticks(0)[0].0, "LeftStickX");
        assert!(reader.sticks(0)[0].1 > 0.99);
        reader.forget(0);
        assert_eq!(reader.sticks(0)[0].1, 0.0);
        assert_eq!(read(&mut reader, held, 16, t).len(), 3, "said again");
        reader.forget_all();
        assert_eq!(read(&mut reader, held, 32, t).len(), 3);
    }

    #[test]
    fn a_pad_past_xinput_s_four_is_ignored() {
        let mut reader = PadReader::new();
        reader.heard_press(7, "South");
        let mut out = Vec::new();
        reader.read(7, &RawPad::default(), Instant::now(), &mut out);
        assert!(out.is_empty());
        assert_eq!(reader.sticks(7)[0].1, 0.0);
    }
}
