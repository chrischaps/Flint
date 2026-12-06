//! Mixer buses as data (#730).
//!
//! Every mixer has `sfx` and `music`, under the main track (where the master
//! low-pass is). A game adds its own in its `flint.toml`, each with a parent
//! and a starting volume, and any bus may start muffled or duck under
//! another (#1218):
//!
//! ```toml
//! [audio.buses.voice]          # under the main track
//! volume = 0.9
//!
//! [audio.buses.ui]
//! parent = "sfx"               # turned down with sfx
//! volume = 0.7
//! lowpass = 6000               # its own low-pass, Hz (20000: open)
//!
//! [audio.buses.music]          # a built-in bus takes no parent
//! volume = 0.8
//! duck = { under = "voice", by_db = -9, attack = 0.08, release = 0.6 }
//!
//! [audio.buses.hall]           # a room for sounds to be sent to (#2077)
//! reverb = { mix = 1, feedback = 0.9, damping = 0.3 }
//! ```
//!
//! A scene may declare its own (#2078): the same table in its file, laid
//! over the project's while the scene is loaded ([`Buses::with_scene`]).
//!
//! A [`Bus`] is a bus's number in its [`Buses`] table, which is also the
//! number the browser's worklet knows it by (`protocol::BUS_SFX`,
//! `BUS_MUSIC`, then a `Command::BusNew` each). A bus volume multiplies its
//! children's, as kira's tracks do; so does a duck, which is a volume.

use flint_core::{FlintError, Result};

/// The key in `flint.toml` that holds the audio settings.
pub const MANIFEST_TABLE: &str = "audio";

/// A project's `flint.toml` as tables, with its name as errors show it;
/// `None` when it has none. Read through the vfs, so a bundle's counts.
pub(crate) fn read_manifest(
    project: &flint_core::project::Project,
) -> Result<Option<(toml::Table, String)>> {
    let file = project.manifest_path();
    if !flint_core::vfs::is_file(&file) {
        return Ok(None);
    }
    let shown = flint_core::project::shown(&file);
    let text = flint_core::vfs::read_to_string(&file)
        .map_err(|e| FlintError::AudioError(format!("{shown}: {e}")))?;
    let tables: toml::Table = text
        .parse()
        .map_err(|e| FlintError::AudioError(format!("{shown}: {e}")))?;
    Ok(Some((tables, shown)))
}

/// What a parent may be called to mean the main track.
pub const MAIN: &str = "master";

/// A bus low-pass's cutoff when it is open, Hz: every bus starts here
/// unless its table says `lowpass`.
pub const LOWPASS_OPEN: f64 = 20_000.0;

/// The lowest cutoff a bus low-pass takes, Hz.
pub const LOWPASS_MIN: f64 = 10.0;

/// The keys `[audio]` may hold: the buses, the one-shot cap, and the
/// project's Doppler factor (#2075, [`crate::doppler::from_manifest`]).
const AUDIO_KEYS: [&str; 3] = ["buses", ONESHOTS_KEY, "doppler"];

/// The `[audio]` key for how many placed one-shots of one sound play at
/// once (#2073; [`MAX_ONESHOTS_PER_SOUND`](crate::engine::MAX_ONESHOTS_PER_SOUND)
/// unsaid).
pub const ONESHOTS_KEY: &str = "oneshots_per_sound";

/// The keys `[audio.buses.<name>]` may hold.
const BUS_KEYS: [&str; 6] = ["parent", "volume", "lowpass", "duck", "reverb", "echo"];

/// [`BUS_KEYS`], as an error says them.
const BUS_KEYS_SAID: &str = "parent, volume, lowpass, duck, reverb, echo";

/// The keys a `reverb` and an `echo` table may hold.
const REVERB_KEYS: [&str; 3] = ["mix", "feedback", "damping"];
const ECHO_KEYS: [&str; 3] = ["time", "feedback", "mix"];

/// The keys a `duck` table may hold.
const DUCK_KEYS: [&str; 4] = ["under", "by_db", "attack", "release"];

/// A mixer bus, by its number in the engine's [`Buses`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct Bus(u8);

#[allow(non_upper_case_globals)]
impl Bus {
    /// Sound effects, and every placed sound unless it names another bus.
    pub const SFX: Bus = Bus(crate::remote::protocol::BUS_SFX);
    /// Music.
    pub const MUSIC: Bus = Bus(crate::remote::protocol::BUS_MUSIC);

    /// The name `Bus` had while it was an enum of two.
    #[deprecated(since = "0.1.0", note = "buses are data now (#730): use `Bus::SFX`")]
    pub const Sfx: Bus = Bus::SFX;
    /// The name `Bus` had while it was an enum of two.
    #[deprecated(since = "0.1.0", note = "buses are data now (#730): use `Bus::MUSIC`")]
    pub const Music: Bus = Bus::MUSIC;

    /// The built-in names, which every [`Buses`] starts with.
    pub const BUILT_IN: [&'static str; 2] = ["sfx", "music"];

    /// No bus: what a sound still playing is on once its bus is gone and
    /// nothing above it is left (#2078). No table has a bus this number
    /// ([`Buses::declare`] stops before it).
    pub(crate) const GONE: Bus = Bus(u8::MAX);

    /// A built-in bus by name ("music"; anything else is sfx). A game's
    /// own buses are known only to its engine: [`Buses::get`].
    #[deprecated(
        since = "0.1.0",
        note = "buses are data now (#730): use `AudioEngine::bus(name)`"
    )]
    pub fn from_name(s: &str) -> Self {
        match s {
            "music" => Bus::MUSIC,
            _ => Bus::SFX,
        }
    }

    /// Its place in the table.
    pub fn index(self) -> usize {
        self.0 as usize
    }

    /// Its number in the worklet's protocol.
    pub(crate) fn code(self) -> u8 {
        self.0
    }
}

/// How a bus dips while anything plays on another (#1218): `by_db` down
/// (0 or less) over `attack` seconds once a sound starts on `under` (or on
/// a bus under it), and back over `release` once the last one there ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Duck {
    pub under: Bus,
    pub by_db: f64,
    pub attack: f64,
    pub release: f64,
}

impl Duck {
    /// The defaults a `duck` table leaves out: the music-under-dialogue
    /// dip, nine decibels in 80 ms and back over 0.6 s.
    pub const BY_DB: f64 = -9.0;
    pub const ATTACK: f64 = 0.08;
    pub const RELEASE: f64 = 0.6;

    /// What the duck multiplies the bus's volume by while it is down.
    pub fn gain(&self) -> f64 {
        10f64.powf(self.by_db / 20.0)
    }
}

/// The mix a `reverb` or an `echo` table has when it doesn't say one.
pub const SPACE_MIX: f64 = 0.3;

/// A bus's reverb (#2077): the room its sounds are heard in. `mix` is how
/// much of what is heard is the room, at equal power (0: none of it, 1:
/// nothing else, for a bus sounds are sent to). `feedback` is how long the
/// tail is (to fall 60 dB: 0.7 half a second, 0.85 a little over one, 0.95
/// nearly four) and `damping`
/// how fast it loses its highs, both 0..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reverb {
    pub mix: f64,
    pub feedback: f64,
    pub damping: f64,
}

impl Reverb {
    /// The longest tail: above this it hardly dies.
    pub const FEEDBACK_MAX: f64 = 0.98;
}

impl Default for Reverb {
    /// A hall, turned down.
    fn default() -> Self {
        Self {
            mix: 0.0,
            feedback: 0.85,
            damping: 0.3,
        }
    }
}

/// A bus's echo (#2077): what it plays, again, `time` seconds later, each
/// repeat `feedback` (0..1) of the one before. `mix` as a [`Reverb`]'s.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Echo {
    pub time: f64,
    pub feedback: f64,
    pub mix: f64,
}

impl Echo {
    /// The shortest and longest an echo takes, seconds.
    pub const TIME: std::ops::RangeInclusive<f64> = 0.01..=4.0;
    /// The most of each repeat that comes round again.
    pub const FEEDBACK_MAX: f64 = 0.95;
}

impl Default for Echo {
    /// Off a near wall, turned down.
    fn default() -> Self {
        Self {
            time: 0.4,
            feedback: 0.35,
            mix: 0.0,
        }
    }
}

/// One bus: its name, the bus it hangs off (`None`: the main track), the
/// volume it starts at (linear amplitude, 1 = unity), its low-pass's
/// starting cutoff (Hz, [`LOWPASS_OPEN`] for none), its duck, if any, and
/// the reverb and echo it starts with (a mix of 0 for none).
#[derive(Debug, Clone, PartialEq)]
pub struct BusDecl {
    pub name: String,
    pub parent: Option<Bus>,
    pub volume: f64,
    pub lowpass: f64,
    pub duck: Option<Duck>,
    pub reverb: Reverb,
    pub echo: Echo,
}

/// A bus as a manifest or a scene asks for it, before the names are
/// numbers: only what it says.
#[derive(Debug, Clone, PartialEq)]
struct Wanted {
    name: String,
    parent: Option<String>,
    volume: Option<f64>,
    lowpass: Option<f64>,
    /// The bus it ducks under, by name, and the rest of the duck.
    duck: Option<(String, Duck)>,
    reverb: Option<Reverb>,
    echo: Option<Echo>,
}

/// What a scene's `[audio.buses.<name>]` says of one bus (#2078): for a bus
/// of the scene's own, all of it; for one the project has, the keys it
/// changes for as long as the scene is loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneBus {
    pub name: String,
    /// The bus above it, by name (`None`: the main track).
    pub parent: Option<String>,
    pub volume: Option<f64>,
    pub lowpass: Option<f64>,
    /// The bus it ducks under, by name, and the rest of the duck (whose
    /// own `under` is not read).
    pub duck: Option<(String, Duck)>,
    pub reverb: Option<Reverb>,
    pub echo: Option<Echo>,
}

/// A scene's buses over its project's (#2078): [`Buses::with_scene`]'s.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneBuses {
    /// The whole table while the scene is loaded: the project's, then the
    /// scene's own.
    pub all: Buses,
    /// What the scene says, each bus after its parent.
    pub says: Vec<SceneBus>,
}

/// An error about a key of `[audio]`, in the file that holds it.
type Bad<'a> = &'a dyn Fn(&str, &str) -> FlintError;

/// Every bus a mixer has, by number: `sfx`, `music`, then a game's. A
/// manifest's are numbered by name (TOML keeps a table sorted), each
/// parent before its children; [`declare`](Self::declare) adds one next.
/// It also carries the `[audio]` table's one setting that is no bus,
/// `oneshots_per_sound`, so a host hands the engine the whole table at once.
#[derive(Debug, Clone, PartialEq)]
pub struct Buses {
    decls: Vec<BusDecl>,
    oneshots_per_sound: usize,
}

impl Default for Buses {
    fn default() -> Self {
        Self::new()
    }
}

/// A number from a table: finite and passing `ok`.
fn number(v: &toml::Value, ok: impl Fn(f64) -> bool) -> Option<f64> {
    flint_core::toml_util::toml_f64(v).filter(|v| v.is_finite() && ok(*v))
}

impl Buses {
    /// The two every mixer has, at unity and open.
    pub fn new() -> Self {
        Self {
            decls: Bus::BUILT_IN
                .iter()
                .map(|&name| BusDecl {
                    name: name.to_string(),
                    parent: None,
                    volume: 1.0,
                    lowpass: LOWPASS_OPEN,
                    duck: None,
                    reverb: Reverb::default(),
                    echo: Echo::default(),
                })
                .collect(),
            oneshots_per_sound: crate::engine::MAX_ONESHOTS_PER_SOUND,
        }
    }

    /// How many placed one-shots of one sound play at once when a call
    /// names no `max_same`: the manifest's `[audio] oneshots_per_sound`, or
    /// [`MAX_ONESHOTS_PER_SOUND`](crate::engine::MAX_ONESHOTS_PER_SOUND).
    pub fn oneshots_per_sound(&self) -> usize {
        self.oneshots_per_sound
    }

    /// The buses a manifest's `[audio]` table declares, over the built-in
    /// two. `file` names the manifest in the errors. A missing `[audio]` or
    /// `[audio.buses]` is the built-in two.
    pub fn from_manifest(tables: &toml::Table, file: &str) -> Result<Self> {
        let mut buses = Self::new();
        let bad = |key: &str, what: &str| bad_key(file, key, what);
        buses.take(&read_wanted(tables, &bad, false)?, &bad)?;
        if let Some(n) = tables
            .get(MANIFEST_TABLE)
            .and_then(|audio| audio.get(ONESHOTS_KEY))
        {
            buses.oneshots_per_sound = n
                .as_integer()
                .filter(|&n| n >= 1)
                .ok_or_else(|| bad(ONESHOTS_KEY, "should be a whole number, 1 or more"))?
                as usize;
        }
        Ok(buses)
    }

    /// This project's buses with a scene's `[audio.buses]` laid over them
    /// (#2078), from the scene file's `tables`; `None` when the scene
    /// declares none. A bus the project hasn't is the scene's own. One it
    /// has (the built-in two included) takes the `volume`, `lowpass`,
    /// `duck`, `reverb` and `echo` the scene says and keeps the rest, its
    /// parent always: a mixer's bus can't move. `file` names the scene in the errors.
    pub fn with_scene(&self, tables: &toml::Table, file: &str) -> Result<Option<SceneBuses>> {
        self.scene_over(tables)
            .map_err(|(key, what)| bad_key(file, &key, &what))
    }

    /// [`with_scene`](Self::with_scene), a mistake as its key under
    /// `[audio]` and what is wrong with it.
    pub fn scene_over(
        &self,
        tables: &toml::Table,
    ) -> std::result::Result<Option<SceneBuses>, (String, String)> {
        // The first mistake, as it was said
        let said = std::cell::RefCell::new(None);
        let bad = |key: &str, what: &str| {
            said.replace(Some((key.to_string(), what.to_string())));
            bad_key("", key, what)
        };
        self.lay_over(tables, &bad).map_err(|e| {
            said.take()
                .unwrap_or_else(|| (String::new(), e.to_string()))
        })
    }

    fn lay_over(&self, tables: &toml::Table, bad: Bad) -> Result<Option<SceneBuses>> {
        let wanted = read_wanted(tables, bad, true)?;
        if wanted.is_empty() {
            return Ok(None);
        }
        let mut all = self.clone();
        all.take(&wanted, bad)?;
        // By number, which puts each bus after its parent.
        let says = all
            .iter()
            .filter_map(|(bus, decl)| {
                let w = wanted.iter().find(|w| w.name == decl.name)?;
                Some(SceneBus {
                    name: decl.name.clone(),
                    parent: all.parent_name(bus).map(str::to_string),
                    volume: w.volume,
                    lowpass: w.lowpass,
                    duck: w.duck.clone(),
                    reverb: w.reverb,
                    echo: w.echo,
                })
            })
            .collect();
        Ok(Some(SceneBuses { all, says }))
    }

    /// Lay `wanted` over this table: new buses made, the keys it says of
    /// one already here changed.
    fn take(&mut self, wanted: &[Wanted], bad: Bad) -> Result<()> {
        // Made parents first, so a bus may name one declared after it.
        let mut stack = Vec::new();
        for i in 0..wanted.len() {
            self.make(i, wanted, &mut stack, bad)?;
        }
        // Every bus is made: each duck's `under` is a number now.
        for w in wanted {
            let Some((under, duck)) = &w.duck else {
                continue;
            };
            let key = format!("buses.{}.duck.under", w.name);
            let bus = self.get(&w.name).expect("made above");
            let Some(under) = self.get(under) else {
                let known: Vec<&str> = self.names().filter(|n| *n != w.name).collect();
                return Err(bad(
                    &key,
                    &format!("no bus `{under}` (the buses are {})", known.join(", ")),
                ));
            };
            self.set_duck(bus, Some(Duck { under, ..*duck }))
                .map_err(|e| bad(&key, &e.to_string()))?;
        }
        Ok(())
    }

    /// The buses a project's `flint.toml` declares (read through the vfs, so
    /// a bundle's manifest counts), or the built-in two when it has none.
    pub fn for_project(project: &flint_core::project::Project) -> Result<Self> {
        match read_manifest(project)? {
            Some((tables, shown)) => Self::from_manifest(&tables, &shown),
            None => Ok(Self::new()),
        }
    }

    /// Declare `wanted[i]`, after its parent, once.
    fn make(
        &mut self,
        i: usize,
        wanted: &[Wanted],
        stack: &mut Vec<usize>,
        bad: Bad,
    ) -> Result<Bus> {
        let w = &wanted[i];
        let name = &w.name;
        let key = format!("buses.{name}");
        if let Some(bus) = self.get(name) {
            // Already here: a built-in, or the project's under a scene's
            // table (or made just now, as another's parent). It takes what
            // is said of it, never a new parent.
            let above = self.parent_name(bus).unwrap_or(MAIN);
            if w.parent.as_deref().is_some_and(|p| p != above) {
                let what = if Bus::BUILT_IN.contains(&name.as_str()) {
                    "a built-in bus hangs off the main track".to_string()
                } else {
                    format!("the project's `{name}` hangs off `{above}`, and a scene can't move it")
                };
                return Err(bad(&format!("{key}.parent"), &what));
            }
            let decl = &mut self.decls[bus.index()];
            decl.volume = w.volume.unwrap_or(decl.volume);
            decl.lowpass = w.lowpass.unwrap_or(decl.lowpass);
            decl.reverb = w.reverb.unwrap_or(decl.reverb);
            decl.echo = w.echo.unwrap_or(decl.echo);
            return Ok(bus);
        }
        if stack.contains(&i) {
            let mut chain: Vec<&str> = stack.iter().map(|&j| wanted[j].name.as_str()).collect();
            chain.push(name);
            return Err(bad(
                &format!("{key}.parent"),
                &format!("a loop: {}", chain.join(" -> ")),
            ));
        }
        stack.push(i);
        let parent = match w.parent.as_deref() {
            None | Some(MAIN) => None,
            Some(p) => match self.get(p) {
                Some(bus) => Some(bus),
                None => match wanted.iter().position(|o| o.name == p) {
                    Some(j) => Some(self.make(j, wanted, stack, bad)?),
                    None => {
                        let mut known: Vec<&str> = self.names().collect();
                        known.extend(wanted.iter().map(|o| o.name.as_str()));
                        known.retain(|n| n != name);
                        known.sort();
                        known.dedup();
                        return Err(bad(
                            &format!("{key}.parent"),
                            &format!(
                                "no bus `{p}` (the buses are {}, and `{MAIN}` is the main track)",
                                known.join(", ")
                            ),
                        ));
                    }
                },
            },
        };
        stack.pop();
        let bus = self
            .declare(name, parent, w.volume.unwrap_or(1.0))
            .map_err(|e| bad(&key, &e.to_string()))?;
        let decl = &mut self.decls[bus.index()];
        decl.lowpass = w.lowpass.unwrap_or(LOWPASS_OPEN);
        decl.reverb = w.reverb.unwrap_or_default();
        decl.echo = w.echo.unwrap_or_default();
        Ok(bus)
    }

    /// Add a bus under `parent` (`None`: the main track), open, dry and
    /// with no duck, or give one that exists a new starting volume. Its number is
    /// the next one.
    pub fn declare(&mut self, name: &str, parent: Option<Bus>, volume: f64) -> Result<Bus> {
        if let Some(bus) = self.get(name) {
            self.decls[bus.index()].volume = volume;
            return Ok(bus);
        }
        if name.is_empty() || name == MAIN {
            return Err(FlintError::AudioError(format!("`{name}` can't name a bus")));
        }
        if parent.is_some_and(|p| p.index() >= self.decls.len()) {
            return Err(FlintError::AudioError(format!(
                "bus `{name}`: its parent isn't a bus"
            )));
        }
        // u8::MAX is protocol::BUS_MAIN.
        if self.decls.len() >= u8::MAX as usize {
            return Err(FlintError::AudioError(format!(
                "bus `{name}`: a mixer has at most {} buses",
                u8::MAX
            )));
        }
        let bus = Bus(self.decls.len() as u8);
        self.decls.push(BusDecl {
            name: name.to_string(),
            parent,
            volume,
            lowpass: LOWPASS_OPEN,
            duck: None,
            reverb: Reverb::default(),
            echo: Echo::default(),
        });
        Ok(bus)
    }

    /// Give `bus` a starting low-pass cutoff, Hz (clamped to
    /// [`LOWPASS_MIN`]..=[`LOWPASS_OPEN`]).
    pub fn set_lowpass(&mut self, bus: Bus, hz: f64) {
        if let Some(d) = self.decls.get_mut(bus.index()) {
            d.lowpass = clamp_lowpass(hz);
        }
    }

    /// Give `bus` a starting reverb, held to the ranges a manifest's is.
    pub fn set_reverb(&mut self, bus: Bus, reverb: Reverb) {
        if let Some(d) = self.decls.get_mut(bus.index()) {
            let default = Reverb::default();
            d.reverb = Reverb {
                mix: clamp_mix(reverb.mix),
                feedback: held(
                    reverb.feedback,
                    0.0..=Reverb::FEEDBACK_MAX,
                    default.feedback,
                ),
                damping: held(reverb.damping, 0.0..=1.0, default.damping),
            };
        }
    }

    /// Give `bus` a starting echo, held to the ranges a manifest's is.
    pub fn set_echo(&mut self, bus: Bus, echo: Echo) {
        if let Some(d) = self.decls.get_mut(bus.index()) {
            let default = Echo::default();
            d.echo = Echo {
                time: held(echo.time, Echo::TIME, default.time),
                feedback: held(echo.feedback, 0.0..=Echo::FEEDBACK_MAX, default.feedback),
                mix: clamp_mix(echo.mix),
            };
        }
    }

    /// Make `bus` duck under `duck.under`, or not (`None`). A bus can't
    /// duck under itself, nor under a bus above or below it: its own
    /// sounds would count as the other's and turn it down.
    pub fn set_duck(&mut self, bus: Bus, duck: Option<Duck>) -> Result<()> {
        if bus.index() >= self.decls.len() {
            return Err(FlintError::AudioError(format!("no bus {}", bus.index())));
        }
        if let Some(d) = &duck {
            let under = self
                .decl(d.under)
                .ok_or_else(|| FlintError::AudioError(format!("no bus {}", d.under.index())))?;
            if d.under == bus {
                return Err(FlintError::AudioError(
                    "a bus can't duck under itself".into(),
                ));
            }
            if self.is_under(bus, d.under) || self.is_under(d.under, bus) {
                return Err(FlintError::AudioError(format!(
                    "`{}` is above or below `{}`, so its sounds would duck it too",
                    under.name,
                    self.decls[bus.index()].name
                )));
            }
        }
        self.decls[bus.index()].duck = duck;
        Ok(())
    }

    /// Whether `bus` hangs off `above`, at any depth.
    pub fn is_under(&self, bus: Bus, above: Bus) -> bool {
        let mut at = self.decl(bus).and_then(|d| d.parent);
        while let Some(p) = at {
            if p == above {
                return true;
            }
            at = self.decl(p).and_then(|d| d.parent);
        }
        false
    }

    /// `bus` and every bus above it, nearest first.
    pub fn with_parents(&self, bus: Bus) -> impl Iterator<Item = Bus> + '_ {
        std::iter::successors(Some(bus).filter(|b| self.decl(*b).is_some()), |b| {
            self.decl(*b).and_then(|d| d.parent)
        })
    }

    /// The bus with this name.
    pub fn get(&self, name: &str) -> Option<Bus> {
        self.decls
            .iter()
            .position(|d| d.name == name)
            .map(|i| Bus(i as u8))
    }

    /// The bus numbered `bus`.
    pub fn decl(&self, bus: Bus) -> Option<&BusDecl> {
        self.decls.get(bus.index())
    }

    /// The name of the bus `bus` hangs off; `None` for one under the main
    /// track (and for no bus).
    pub fn parent_name(&self, bus: Bus) -> Option<&str> {
        self.decl(self.decl(bus)?.parent?).map(|p| p.name.as_str())
    }

    /// Every bus, by number.
    pub fn iter(&self) -> impl Iterator<Item = (Bus, &BusDecl)> {
        self.decls
            .iter()
            .enumerate()
            .map(|(i, d)| (Bus(i as u8), d))
    }

    /// The buses' names, by number.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.decls.iter().map(|d| d.name.as_str())
    }

    pub fn len(&self) -> usize {
        self.decls.len()
    }

    /// Keep the first `len` buses and forget the rest, with every duck
    /// under one of them (#2078).
    pub(crate) fn truncate(&mut self, len: usize) {
        self.decls.truncate(len);
        for d in &mut self.decls {
            d.duck = d.duck.filter(|duck| duck.under.index() < len);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.decls.is_empty()
    }
}

/// A cutoff a bus low-pass can take: [`LOWPASS_MIN`]..=[`LOWPASS_OPEN`]
/// Hz, open for anything not a number.
pub fn clamp_lowpass(hz: f64) -> f64 {
    if hz.is_nan() {
        return LOWPASS_OPEN;
    }
    hz.clamp(LOWPASS_MIN, LOWPASS_OPEN)
}

/// `file: [audio] key: what`.
fn bad_key(file: &str, key: &str, what: &str) -> FlintError {
    FlintError::AudioError(format!("{file}: [audio] {key}: {what}"))
}

/// The buses an `[audio]` table (a manifest's, or a scene's #2078) asks
/// for, each key checked; none when there is no table. A scene's takes
/// `buses` alone: the one-shot cap and Doppler are the project's.
fn read_wanted(tables: &toml::Table, bad: Bad, scene: bool) -> Result<Vec<Wanted>> {
    let Some(audio) = tables.get(MANIFEST_TABLE) else {
        return Ok(Vec::new());
    };
    let audio = audio
        .as_table()
        .ok_or_else(|| bad("", "should be a table"))?;
    let takes: &[&str] = if scene { &["buses"] } else { &AUDIO_KEYS };
    if let Some(key) = audio.keys().find(|k| !takes.contains(&k.as_str())) {
        return Err(bad(
            key,
            if scene && AUDIO_KEYS.contains(&key.as_str()) {
                "the project's alone: it goes in flint.toml (a scene's [audio] takes `buses`)"
            } else if scene {
                "unknown key (a scene's [audio] takes `buses`)"
            } else {
                "unknown key (the keys are `buses`, `oneshots_per_sound` and `doppler`)"
            },
        ));
    }
    let Some(list) = audio.get("buses") else {
        return Ok(Vec::new());
    };
    let list = list
        .as_table()
        .ok_or_else(|| bad("buses", "should be a table of buses"))?;
    let mut wanted = Vec::new();
    for (name, decl) in list {
        let key = format!("buses.{name}");
        let decl = decl
            .as_table()
            .ok_or_else(|| bad(&key, &format!("should be a table ({BUS_KEYS_SAID})")))?;
        if let Some(k) = decl.keys().find(|k| !BUS_KEYS.contains(&k.as_str())) {
            return Err(bad(
                &format!("{key}.{k}"),
                &format!("unknown key (the keys are {BUS_KEYS_SAID})"),
            ));
        }
        let parent = match decl.get("parent") {
            None => None,
            Some(toml::Value::String(p)) => Some(p.clone()),
            Some(_) => return Err(bad(&format!("{key}.parent"), "should be a bus name")),
        };
        let volume = decl
            .get("volume")
            .map(|v| {
                number(v, |v| v >= 0.0)
                    .ok_or_else(|| bad(&format!("{key}.volume"), "should be a number, 0 or more"))
            })
            .transpose()?;
        let lowpass = decl
            .get("lowpass")
            .map(|v| {
                number(v, |v| (LOWPASS_MIN..=LOWPASS_OPEN).contains(&v)).ok_or_else(|| {
                    bad(
                        &format!("{key}.lowpass"),
                        &format!(
                            "should be a cutoff in Hz, from {LOWPASS_MIN} to {LOWPASS_OPEN} (open)"
                        ),
                    )
                })
            })
            .transpose()?;
        let duck = decl
            .get("duck")
            .map(|d| read_duck(d, &format!("{key}.duck"), bad))
            .transpose()?;
        let reverb = decl
            .get("reverb")
            .map(|r| read_reverb(r, &format!("{key}.reverb"), bad))
            .transpose()?;
        let echo = decl
            .get("echo")
            .map(|e| read_echo(e, &format!("{key}.echo"), bad))
            .transpose()?;
        wanted.push(Wanted {
            name: name.clone(),
            parent,
            volume,
            lowpass,
            duck,
            reverb,
            echo,
        });
    }
    Ok(wanted)
}

/// A value in `range`, `default` for anything not a number.
fn held(v: f64, range: std::ops::RangeInclusive<f64>, default: f64) -> f64 {
    if v.is_nan() {
        return default;
    }
    v.clamp(*range.start(), *range.end())
}

/// A reverb's or an echo's mix: 0..=1, none for anything not a number.
pub fn clamp_mix(mix: f64) -> f64 {
    held(mix, 0.0..=1.0, 0.0)
}

/// A `reverb` or `echo` table, its keys all ones it takes.
fn space_table<'v>(
    value: &'v toml::Value,
    key: &str,
    keys: &[&str],
    bad: Bad,
) -> Result<&'v toml::Table> {
    let said = keys.join(", ");
    let table = value
        .as_table()
        .ok_or_else(|| bad(key, &format!("should be a table ({said})")))?;
    match table.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(bad(
            &format!("{key}.{k}"),
            &format!("unknown key (the keys are {said})"),
        )),
        None => Ok(table),
    }
}

/// One number of such a table, in `range`.
fn space_number(
    table: &toml::Table,
    key: &str,
    name: &str,
    default: f64,
    range: std::ops::RangeInclusive<f64>,
    bad: Bad,
) -> Result<f64> {
    let Some(v) = table.get(name) else {
        return Ok(default);
    };
    number(v, |v| range.contains(&v)).ok_or_else(|| {
        bad(
            &format!("{key}.{name}"),
            &format!(
                "should be a number from {} to {}",
                range.start(),
                range.end()
            ),
        )
    })
}

fn read_reverb(value: &toml::Value, key: &str, bad: Bad) -> Result<Reverb> {
    let table = space_table(value, key, &REVERB_KEYS, bad)?;
    let default = Reverb::default();
    Ok(Reverb {
        mix: space_number(table, key, "mix", SPACE_MIX, 0.0..=1.0, bad)?,
        feedback: space_number(
            table,
            key,
            "feedback",
            default.feedback,
            0.0..=Reverb::FEEDBACK_MAX,
            bad,
        )?,
        damping: space_number(table, key, "damping", default.damping, 0.0..=1.0, bad)?,
    })
}

fn read_echo(value: &toml::Value, key: &str, bad: Bad) -> Result<Echo> {
    let table = space_table(value, key, &ECHO_KEYS, bad)?;
    let default = Echo::default();
    Ok(Echo {
        time: space_number(table, key, "time", default.time, Echo::TIME, bad)?,
        feedback: space_number(
            table,
            key,
            "feedback",
            default.feedback,
            0.0..=Echo::FEEDBACK_MAX,
            bad,
        )?,
        mix: space_number(table, key, "mix", SPACE_MIX, 0.0..=1.0, bad)?,
    })
}

/// A `duck` table: the bus it ducks under (by name, made a number once
/// every bus is) and the rest, each checked.
fn read_duck(value: &toml::Value, key: &str, bad: Bad) -> Result<(String, Duck)> {
    let table = value
        .as_table()
        .ok_or_else(|| bad(key, "should be a table (under, by_db, attack, release)"))?;
    if let Some(k) = table.keys().find(|k| !DUCK_KEYS.contains(&k.as_str())) {
        return Err(bad(
            &format!("{key}.{k}"),
            "unknown key (the keys are under, by_db, attack, release)",
        ));
    }
    let under = match table.get("under") {
        Some(toml::Value::String(u)) if u != MAIN => u.clone(),
        Some(toml::Value::String(_)) => {
            return Err(bad(
                &format!("{key}.under"),
                "should be a bus, not the main track",
            ))
        }
        Some(_) => return Err(bad(&format!("{key}.under"), "should be a bus name")),
        None => {
            return Err(bad(
                &format!("{key}.under"),
                "missing: the bus whose sounds duck this one",
            ))
        }
    };
    let read = |k: &str, default: f64, ok: fn(f64) -> bool, what: &str| match table.get(k) {
        None => Ok(default),
        Some(v) => number(v, ok).ok_or_else(|| bad(&format!("{key}.{k}"), what)),
    };
    let by_db = read(
        "by_db",
        Duck::BY_DB,
        |v| v <= 0.0,
        "should be decibels, 0 or less (a duck turns a bus down)",
    )?;
    let attack = read(
        "attack",
        Duck::ATTACK,
        |v| v >= 0.0,
        "should be seconds, 0 or more",
    )?;
    let release = read(
        "release",
        Duck::RELEASE,
        |v| v >= 0.0,
        "should be seconds, 0 or more",
    )?;
    Ok((
        under,
        Duck {
            under: Bus::SFX,
            by_db,
            attack,
            release,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Buses> {
        Buses::from_manifest(&text.parse().unwrap(), "flint.toml")
    }

    #[test]
    fn a_manifest_adds_buses_parents_first_and_sets_a_built_ins_volume() {
        let buses = read(
            r#"
            [project]
            id = "x"
            [audio.buses.footsteps]
            parent = "foley"
            [audio.buses.foley]
            parent = "sfx"
            volume = 0.5
            [audio.buses.voice]
            volume = 0.9
            [audio.buses.music]
            volume = 0.8
            "#,
        )
        .unwrap();
        let names: Vec<&str> = buses.names().collect();
        assert_eq!(names, ["sfx", "music", "foley", "footsteps", "voice"]);
        let foley = buses.get("foley").unwrap();
        assert_eq!(buses.decl(foley).unwrap().parent, Some(Bus::SFX));
        assert_eq!(
            buses.decl(buses.get("footsteps").unwrap()).unwrap().parent,
            Some(foley)
        );
        assert_eq!(buses.decl(Bus::MUSIC).unwrap().volume, 0.8);
        assert_eq!(
            buses.decl(buses.get("voice").unwrap()).unwrap().parent,
            None
        );
        assert_eq!(read("").unwrap(), Buses::new());
    }

    /// #1218: a built-in bus ducks under a game's, named before it is
    /// made, and any bus may start muffled.
    #[test]
    fn a_bus_ducks_under_another_and_starts_at_its_lowpass() {
        let buses = read(
            r#"
            [audio.buses.music]
            duck = { under = "voice", by_db = -12, attack = 0.1 }
            [audio.buses.radio]
            parent = "sfx"
            lowpass = 3000
            [audio.buses.voice]
            "#,
        )
        .unwrap();
        let voice = buses.get("voice").unwrap();
        let music = buses.decl(Bus::MUSIC).unwrap();
        assert_eq!(
            music.duck,
            Some(Duck {
                under: voice,
                by_db: -12.0,
                attack: 0.1,
                release: Duck::RELEASE,
            })
        );
        assert!((music.duck.unwrap().gain() - 0.2512).abs() < 1e-3);
        assert_eq!(music.lowpass, LOWPASS_OPEN);
        let radio = buses.get("radio").unwrap();
        assert_eq!(buses.decl(radio).unwrap().lowpass, 3000.0);
        assert_eq!(
            buses.with_parents(radio).collect::<Vec<_>>(),
            [radio, Bus::SFX]
        );
        assert!(buses.is_under(radio, Bus::SFX) && !buses.is_under(Bus::SFX, radio));
    }

    /// #2077: a bus's room and its echo, each with what the table leaves
    /// out, a built-in's too; a bus that says nothing is dry.
    #[test]
    fn a_bus_takes_a_reverb_and_an_echo() {
        let buses = read(
            r#"
            [audio.buses.hall]
            reverb = { mix = 1, feedback = 0.9, damping = 0.2 }
            [audio.buses.shore]
            echo = { time = 1.3 }
            [audio.buses.sfx]
            reverb = { mix = 0 }
            [audio.buses.voice]
            "#,
        )
        .unwrap();
        let decl = |name: &str| buses.decl(buses.get(name).unwrap()).unwrap();
        let hall = Reverb {
            mix: 1.0,
            feedback: 0.9,
            damping: 0.2,
        };
        assert_eq!(decl("hall").reverb, hall);
        assert_eq!(decl("hall").echo, Echo::default());
        let shore = Echo {
            time: 1.3,
            mix: SPACE_MIX,
            ..Echo::default()
        };
        assert_eq!(decl("shore").echo, shore);
        assert_eq!(decl("sfx").reverb, Reverb::default(), "a mix of 0");
        assert_eq!(decl("voice").reverb.mix, 0.0);
        assert_eq!(decl("voice").echo.mix, 0.0);

        let mut buses = Buses::new();
        let wild = Echo {
            time: 90.0,
            feedback: 2.0,
            mix: f64::NAN,
        };
        buses.set_echo(Bus::SFX, wild);
        let kept = buses.decl(Bus::SFX).unwrap().echo;
        assert_eq!((kept.time, kept.feedback, kept.mix), (4.0, 0.95, 0.0));

        let err = |t: &str| read(t).unwrap_err().to_string();
        assert!(err("[audio.buses.sfx]\nreverb = 0.3\n")
            .contains("buses.sfx.reverb: should be a table"));
        assert!(err("[audio.buses.sfx]\nreverb = { wet = 1 }\n")
            .contains("reverb.wet: unknown key (the keys are mix, feedback, damping)"));
        assert!(err("[audio.buses.sfx]\nreverb = { feedback = 1 }\n")
            .contains("reverb.feedback: should be a number from 0 to 0.98"));
        assert!(err("[audio.buses.sfx]\necho = { time = 0 }\n")
            .contains("echo.time: should be a number from 0.01 to 4"));
        assert!(err("[audio.buses.sfx]\necho = { mix = \"wet\" }\n")
            .contains("echo.mix: should be a number"));
    }

    #[test]
    fn a_wrong_bus_is_an_error_naming_the_file_and_key() {
        let err = |t: &str| read(t).unwrap_err().to_string();
        assert!(err("[audio.buses.ui]\nparent = \"hud\"\n")
            .contains("flint.toml: [audio] buses.ui.parent: no bus `hud`"));
        assert!(
            err("[audio.buses.a]\nparent = \"b\"\n[audio.buses.b]\nparent = \"a\"\n")
                .contains("a loop: a -> b -> a")
        );
        assert!(err("[audio.buses.ui]\nvolum = 1\n").contains("buses.ui.volum: unknown key"));
        assert!(err("[audio.buses.ui]\nvolume = -1\n").contains("0 or more"));
        assert!(err("[audio.buses.sfx]\nparent = \"music\"\n").contains("main track"));
        assert!(err("[audio.buses.master]\n").contains("can't name a bus"));
        assert!(err("[audio]\nbus = 1\n").contains("unknown key"));
        assert!(
            read("[audio.buses.ui]\nvolume = 1\n").is_ok(),
            "an integer volume"
        );
        // #1218's keys.
        assert!(
            err("[audio.buses.ui]\nlowpass = 5\n").contains("buses.ui.lowpass: should be a cutoff")
        );
        assert!(err("[audio.buses.ui]\nlowpass = 30000\n").contains("from 10 to 20000"));
        assert!(err("[audio.buses.music]\nduck = { under = \"vox\" }\n")
            .contains("buses.music.duck.under: no bus `vox`"));
        assert!(err("[audio.buses.music]\nduck = { by_db = -3 }\n").contains("duck.under: missing"));
        assert!(
            err("[audio.buses.music]\nduck = { under = \"sfx\", by_db = 3 }\n")
                .contains("duck.by_db: should be decibels, 0 or less")
        );
        assert!(
            err("[audio.buses.music]\nduck = { under = \"sfx\", hold = 1 }\n")
                .contains("duck.hold: unknown key")
        );
        assert!(err("[audio.buses.music]\nduck = { under = \"music\" }\n")
            .contains("can't duck under itself"));
        assert!(
            err("[audio.buses.ui]\nparent = \"sfx\"\nduck = { under = \"sfx\" }\n")
                .contains("`sfx` is above or below `ui`")
        );
        assert!(err("[audio.buses.music]\nduck = { under = \"master\" }\n")
            .contains("not the main track"));
    }
}
