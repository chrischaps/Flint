//! The trails themselves: no GPU, no world.
//!
//! A [`TrailStore`] holds every ribbon of a scene. A ribbon (a [`Strand`])
//! is a run of points laid as its owner moves ([`TrailStore::feed`]); each
//! is one [`TrailPoint`] of 20 bytes, which the vertex shader reads twice,
//! once for each side of the ribbon, and pushes apart across the view
//! (#2366). A point is written when it is laid and never again (but the
//! head, which follows the owner, and the point behind it, whose tangent
//! the next point settles): how old a point is, and so its colour and
//! width, is the shader's to work out from its `birth` and the frame's
//! `now`.
//!
//! The points live in one arena, in chunks of [`CHUNK_POINTS`]. A strand
//! is a queue of chunks, so a ribbon grows without moving and its tail is
//! given back a chunk at a time; a chunk begins with a copy of the last
//! point of the one before, so each draws as its own triangle strip with no
//! gap between them. What a frame changed is a few
//! [`dirty`](TrailStore::dirty) ranges, which is all a renderer uploads.
//! Each chunk keeps a box round its points and the length of its laid
//! segments, so a strip ([`TrailDraw`]) says where it is and how far apart
//! its points are: a renderer leaves out a strip off screen and every other
//! point of one whose points are close together on screen.
//!
//! A store may be drawn only up to a time ([`Reveal`]): every point laid
//! after it is left out by the fragment stage, which has each fragment's
//! `birth`. Nothing here changes while one is on: ribbons are fed, kept and
//! dropped as ever, so the time can run back and forth over them.

use bytemuck::{Pod, Zeroable};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// Points in a chunk of the arena. A chunk starts at a multiple of it.
pub const CHUNK_POINTS: usize = 64;

/// How far the head may leave the line of its last segment, in spacings,
/// before a point is laid early, when a trail's `max_spacing` lets straight
/// runs go without.
const STRAIGHT: f32 = 0.5;

/// A head that moves this far in one frame was put somewhere else, not
/// flown there: the ribbon ends where it was and another begins.
const JUMP: f32 = 600.0;

/// How many times brighter the very end of a revealed ribbon is drawn,
/// when the reveal has a glow.
pub const GLOW_PEAK: f32 = 5.0;

/// How much of the scene's ribbons is drawn: all of them, or only the
/// points laid at or before a game time, the newest of those brightened.
/// The fragment stage of `trail.wgsl` does it; [`Reveal::light`] is the
/// same sum, for a test and for whoever wants to know.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reveal {
    /// The game time drawn up to, seconds; under 0, everything is drawn.
    pub until: f32,
    /// Seconds before `until` over which a ribbon brightens towards its
    /// end: [`GLOW_PEAK`] times at `until`, once at `until - glow`. 0: none.
    pub glow: f32,
}

impl Default for Reveal {
    fn default() -> Self {
        Self::ALL
    }
}

impl Reveal {
    /// Everything drawn, as every scene starts.
    pub const ALL: Reveal = Reveal {
        until: -1.0,
        glow: 0.0,
    };

    /// Up to `until` with the last `glow` seconds brightened. A negative
    /// `until`, or one that is no number, is [`Reveal::ALL`].
    pub fn up_to(until: f64, glow: f64) -> Self {
        // NaN is no number either: is_finite and the sign both refuse it
        if !until.is_finite() || until < 0.0 {
            return Self::ALL;
        }
        Self {
            until: until as f32,
            glow: if glow.is_finite() {
                glow.max(0.0) as f32
            } else {
                0.0
            },
        }
    }

    /// Whether everything is drawn.
    pub fn is_all(&self) -> bool {
        self.until < 0.0
    }

    /// What a point laid at `birth` is drawn at: `None` when it is past
    /// the time, else what its colour is multiplied by (1, or up to
    /// [`GLOW_PEAK`] within the glow).
    pub fn light(&self, birth: f32) -> Option<f32> {
        if self.is_all() {
            return Some(1.0);
        }
        if birth > self.until {
            return None;
        }
        if self.glow <= 0.0 {
            return Some(1.0);
        }
        let k = ((birth - (self.until - self.glow)) / self.glow).clamp(0.0, 1.0);
        Some(1.0 + (GLOW_PEAK - 1.0) * k * k)
    }

    /// As the shader's camera block holds it: until, glow, the peak, unused.
    pub fn gpu(&self) -> [f32; 4] {
        [self.until, self.glow, GLOW_PEAK, 0.0]
    }
}

/// One point of a ribbon, as the arena and the GPU hold it: 20 bytes, read
/// by `trail.wgsl` as five words.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct TrailPoint {
    pub position: [f32; 3],
    /// The game time the point was laid at, seconds.
    pub birth: f32,
    /// The way the ribbon runs here, three signed 10-bit numbers (x in the
    /// low bits), each -511..=511 for -1..=1 ([`pack_tangent`]); zero at a
    /// ribbon's first point until it has a second. Only its direction
    /// counts: the shader crosses it with the way to the eye.
    pub tangent: u32,
}

/// The bytes of a [`TrailPoint`]: what `trail.wgsl` steps by.
pub const POINT_BYTES: usize = 20;
const _: () = assert!(std::mem::size_of::<TrailPoint>() == POINT_BYTES);

/// A direction as a [`TrailPoint`] holds it: each part of `t` (held to
/// -1..=1) to the nearest 511th. Within a tenth of a degree of the way it
/// was, and zero stays zero.
pub fn pack_tangent(t: [f32; 3]) -> u32 {
    let q = |v: f32| ((v.clamp(-1.0, 1.0) * 511.0).round() as i32 & 0x3ff) as u32;
    q(t[0]) | (q(t[1]) << 10) | (q(t[2]) << 20)
}

/// The direction [`pack_tangent`] packed, unit length, or zero.
pub fn unpack_tangent(w: u32) -> [f32; 3] {
    // Shifted up to the sign bit and back down, as the shader does
    let part = |shift: u32| (((w << (22 - shift)) as i32) >> 22) as f32;
    unit([part(0), part(10), part(20)])
}

impl TrailPoint {
    fn new(position: [f32; 3], tangent: [f32; 3], birth: f32) -> Self {
        Self {
            position,
            birth,
            tangent: pack_tangent(tangent),
        }
    }

    /// The way the ribbon runs here, unit length, or zero.
    pub fn tangent(&self) -> [f32; 3] {
        unpack_tangent(self.tangent)
    }
}

/// How a ribbon's colour goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrailBlend {
    Additive,
    Alpha,
}

/// A `trail` component as read: how its ribbon is laid and drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailStyle {
    pub color: [f32; 4],
    pub color_end: [f32; 4],
    pub width: f32,
    pub width_end: f32,
    pub lifetime: f32,
    pub keep: bool,
    pub brightness: f32,
    pub min_pixels: f32,
    pub blend: TrailBlend,
    pub spacing: f32,
    pub max_spacing: f32,
    pub max_points: usize,
}

impl Default for TrailStyle {
    fn default() -> Self {
        Self {
            color: [1.0; 4],
            color_end: [1.0, 1.0, 1.0, 0.0],
            width: 0.4,
            width_end: 0.0,
            lifetime: 1.0,
            keep: false,
            brightness: 1.0,
            min_pixels: 0.0,
            blend: TrailBlend::Additive,
            spacing: 0.5,
            max_spacing: 0.5,
            max_points: 4096,
        }
    }
}

/// A strand's share of the arena: points `first..len` of chunk `index`.
#[derive(Clone, Copy, Debug)]
struct Chunk {
    index: u32,
    first: u16,
    len: u16,
}

/// One ribbon.
#[derive(Debug)]
struct Strand {
    owner: u64,
    style: TrailStyle,
    chunks: VecDeque<Chunk>,
    /// Whether its last point is a head following the owner.
    live: bool,
    /// The way its last laid segment ran.
    last_dir: [f32; 3],
    /// Where its last laid point is (the one behind the head).
    last_laid: [f32; 3],
    /// Its points, a chunk's first-point copy not counted.
    points: usize,
}

/// What a chunk of the arena knows of its points: a box round every place
/// they have been (the head's too, as it moved), and of the segments laid
/// in it the longest and the sharpest turn from one to the next.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ChunkShape {
    lo: [f32; 3],
    hi: [f32; 3],
    longest: f32,
    /// Radians.
    turn: f32,
    /// The way its last laid segment runs, unit length; zero before one.
    way: [f32; 3],
}

impl ChunkShape {
    const EMPTY: ChunkShape = ChunkShape {
        lo: [f32::INFINITY; 3],
        hi: [f32::NEG_INFINITY; 3],
        longest: 0.0,
        turn: 0.0,
        way: [0.0; 3],
    };

    fn grow(&mut self, p: [f32; 3]) {
        for (i, v) in p.into_iter().enumerate() {
            self.lo[i] = self.lo[i].min(v);
            self.hi[i] = self.hi[i].max(v);
        }
    }

    /// A segment laid from `a` to `b`: its length, and its turn from the
    /// one before.
    fn lay(&mut self, a: [f32; 3], b: [f32; 3]) {
        let run = sub(b, a);
        let len = length(run);
        if len <= 1e-6 {
            return;
        }
        let way = [run[0] / len, run[1] / len, run[2] / len];
        if self.way != [0.0; 3] {
            self.turn = self.turn.max(dot(self.way, way).clamp(-1.0, 1.0).acos());
        }
        self.longest = self.longest.max(len);
        self.way = way;
    }
}

/// One triangle strip of the frame: a chunk of a strand, points
/// `first..first + count` of the arena.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrailDraw {
    pub first: u32,
    /// Two or more.
    pub count: u32,
    /// Its strand's place in [`TrailStore::slots`].
    pub slot: u32,
    pub blend: TrailBlend,
    /// A box round its points.
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    /// Its longest laid segment, metres; 0 when none is laid yet (a head
    /// and the point behind it).
    pub step: f32,
    /// The sharpest turn from one laid segment to the next, radians.
    pub turn: f32,
}

impl TrailDraw {
    fn of(first: u32, count: u32, slot: u32, blend: TrailBlend, shape: &ChunkShape) -> Self {
        Self {
            first,
            count,
            slot,
            blend,
            lo: shape.lo,
            hi: shape.hi,
            step: shape.longest,
            turn: shape.turn,
        }
    }

    /// The strip of points `first..first + count` of `points`, its box,
    /// step and turn measured from them: what a replay, which has no chunk
    /// shapes, draws.
    pub fn measured(
        points: &[TrailPoint],
        first: u32,
        count: u32,
        slot: u32,
        blend: TrailBlend,
    ) -> Self {
        let mut shape = ChunkShape::EMPTY;
        let run = &points[first as usize..(first + count) as usize];
        for p in run {
            shape.grow(p.position);
        }
        for w in run.windows(2) {
            shape.lay(w[0].position, w[1].position);
        }
        Self::of(first, count, slot, blend, &shape)
    }

    /// The most a strip drawn at every `stride`th point strays from the
    /// points it leaves out, as a share of a pixel, when its segments are
    /// at most `apart` pixels long: a chord over `stride` segments, each
    /// turning at most `turn` from the last, is at most `stride x apart`
    /// long, and an arc that turns through `stride x turn` strays from its
    /// chord by about an eighth of the chord's length times that angle. A
    /// segment's length in pixels is at most its length in
    /// metres over a pixel's at the strip's nearest, from any side, so this
    /// holds however the strip is seen.
    pub fn stray(&self, stride: u32, apart: f32) -> f32 {
        let k = stride as f32;
        k * apart * (k * self.turn) / 8.0
    }

    /// The point a strip drawn at every `stride`th point starts at, and
    /// how many it draws. It keeps its first and last, and between them the
    /// points whose place in their chunk is a multiple of `stride` (a power
    /// of two), so the points kept stay put as the tail fades and the head
    /// lays more. Returns (how far past `first` the second kept point is,
    /// how many points are drawn).
    pub fn thinned(&self, stride: u32) -> (u32, u32) {
        let stride = stride.max(1);
        let at = self.first % CHUNK_POINTS as u32;
        let last = at + self.count - 1;
        // The first multiple of the stride after the first point
        let next = (at / stride + 1) * stride;
        let between = (last.saturating_sub(next)).div_ceil(stride);
        ((next - at).min(self.count - 1), 2 + between)
    }
}

/// Every ribbon of a scene.
#[derive(Debug)]
pub struct TrailStore {
    /// Which store this is, of every one the process made: a renderer that
    /// outlives a scene tells the next scene's store from the last one's.
    uid: u64,
    /// The points, chunk after chunk.
    arena: Vec<TrailPoint>,
    /// Each chunk's box and laid length, by its index.
    shapes: Vec<ChunkShape>,
    free: Vec<u32>,
    strands: BTreeMap<u32, Strand>,
    /// Each owner's live strand.
    live: HashMap<u64, u32>,
    next_id: u32,
    dirty: Vec<(u32, u32)>,
    revision: u64,
    now: f32,
    draws: Vec<TrailDraw>,
    slots: Vec<TrailStyle>,
    /// How much of it is drawn. A new store's is everything, and nothing
    /// but [`set_reveal`](Self::set_reveal) changes it.
    reveal: Reveal,
    /// Owners whose ribbon reached its `max_points` since the last
    /// [`take_capped`](Self::take_capped): its oldest points are dropping.
    capped: Vec<u64>,
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn length(a: [f32; 3]) -> f32 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = length(a);
    if l > 1e-6 {
        [a[0] / l, a[1] / l, a[2] / l]
    } else {
        [0.0; 3]
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Default for TrailStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TrailStore {
    pub fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self {
            uid: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            arena: Vec::new(),
            shapes: Vec::new(),
            free: Vec::new(),
            strands: BTreeMap::new(),
            live: HashMap::new(),
            next_id: 0,
            dirty: Vec::new(),
            revision: 0,
            now: 0.0,
            draws: Vec::new(),
            slots: Vec::new(),
            reveal: Reveal::ALL,
            capped: Vec::new(),
        }
    }

    /// A store as a frame capture kept it (#2345): the arena, the frame's
    /// strips and each strip's style, at game time `now`. It holds no
    /// ribbon to feed, only the frame to draw again.
    pub fn replayed(
        arena: Vec<TrailPoint>,
        draws: Vec<TrailDraw>,
        slots: Vec<TrailStyle>,
        now: f32,
        reveal: Reveal,
    ) -> Self {
        Self {
            arena,
            draws,
            slots,
            now,
            reveal,
            revision: 1,
            ..Self::new()
        }
    }

    /// Draw the ribbons only up to a time, or all of them again
    /// ([`Reveal::ALL`]). It changes no point: what is fed while one is on
    /// is laid and kept as ever, and shows when the time reaches it.
    pub fn set_reveal(&mut self, reveal: Reveal) {
        self.reveal = reveal;
    }

    /// How much of the store is drawn.
    pub fn reveal(&self) -> Reveal {
        self.reveal
    }

    /// Which store this is: no two a process makes share one.
    pub fn uid(&self) -> u64 {
        self.uid
    }

    /// Start a frame's changes at game time `now`: the dirty ranges of the
    /// frame before are forgotten.
    pub fn begin(&mut self, now: f32) {
        self.revision += 1;
        self.dirty.clear();
        self.now = now;
    }

    /// `owner` is at `position` this frame: its ribbon's head follows, and
    /// a point is laid behind it once it has moved far enough. An owner
    /// with no ribbon begins one here.
    pub fn feed(&mut self, owner: u64, position: [f32; 3], style: &TrailStyle) {
        let now = self.now;
        let Some(&id) = self.live.get(&owner) else {
            self.start(owner, position, style);
            return;
        };
        let (last, head, last_dir, last_laid) = {
            let s = self
                .strands
                .get_mut(&id)
                .expect("a live strand is in the map");
            s.style = *style;
            let last = *s.chunks.back().expect("a strand has a chunk");
            (
                last,
                self.arena[Self::at(last.index, last.len - 1)],
                s.last_dir,
                s.last_laid,
            )
        };
        // Put somewhere else at once: a new ribbon, not a line across the scene
        if length(sub(position, head.position)) > JUMP {
            self.cut(owner);
            self.start(owner, position, style);
            return;
        }
        let along = sub(position, last_laid);
        let run = length(along);
        let dir = if run > 1e-5 { unit(along) } else { last_dir };

        let spacing = style.spacing.max(0.01);
        let far = style.max_spacing.max(spacing);
        let first_segment = length(last_dir) == 0.0;
        // How far the head has left the line its last segment ran on
        let ahead = dot(along, last_dir);
        let off = length(sub(
            along,
            [
                last_dir[0] * ahead,
                last_dir[1] * ahead,
                last_dir[2] * ahead,
            ],
        ));
        let turned = !first_segment && off > spacing * STRAIGHT;
        if run < spacing || !(run >= far || turned || first_segment) {
            self.put(last.index, last.len - 1, position, dir, now);
            return;
        }
        // The head becomes a laid point. A turn is laid where the head was
        // a frame ago, the last place still on the line, so a corner after
        // a long straight is where it was flown
        let back = length(sub(head.position, last_laid));
        let (lay_at, lay_birth) = if turned && run < far && back >= spacing {
            (head.position, head.birth)
        } else {
            (position, now)
        };
        let lay_dir = unit(sub(lay_at, last_laid));
        self.put(last.index, last.len - 1, lay_at, lay_dir, lay_birth);
        // The point behind it now knows the way the ribbon leaves it, so
        // its tangent is the mean of the two
        if last.len >= 2 {
            let behind = last.len - 2;
            let mean = if first_segment {
                lay_dir
            } else {
                unit([
                    last_dir[0] + lay_dir[0],
                    last_dir[1] + lay_dir[1],
                    last_dir[2] + lay_dir[2],
                ])
            };
            let p = self.arena[Self::at(last.index, behind)];
            self.put(last.index, behind, p.position, mean, p.birth);
            // A chunk's first point is the last of the chunk before it
            if behind == 0 {
                let s = &self.strands[&id];
                if s.chunks.len() >= 2 {
                    let before = s.chunks[s.chunks.len() - 2];
                    self.put(before.index, before.len - 1, p.position, mean, p.birth);
                }
            }
        }
        {
            let s = self.strands.get_mut(&id).expect("live");
            s.last_dir = lay_dir;
            s.last_laid = lay_at;
        }
        let onward = sub(position, lay_at);
        let head_dir = if length(onward) > 1e-5 {
            unit(onward)
        } else {
            lay_dir
        };
        self.push_point(id, position, head_dir, now);
    }

    /// End `owner`'s ribbon where it is. What it has laid stays and fades
    /// as it would; the owner's next [`feed`](Self::feed) begins another.
    pub fn cut(&mut self, owner: u64) {
        if let Some(id) = self.live.remove(&owner) {
            if let Some(s) = self.strands.get_mut(&id) {
                s.live = false;
            }
        }
    }

    /// End the ribbon of every owner `seen` doesn't hold: an entity that is
    /// gone, hidden or no longer laying.
    pub fn cut_unseen(&mut self, seen: &dyn Fn(u64) -> bool) {
        let gone: Vec<u64> = self.live.keys().copied().filter(|o| !seen(*o)).collect();
        for owner in gone {
            self.cut(owner);
        }
    }

    /// Give every ribbon of an owner `style_of` knows its style of this
    /// frame, the ended ones too: a path's brightness is its owner's.
    pub fn restyle(&mut self, style_of: &dyn Fn(u64) -> Option<TrailStyle>) {
        for s in self.strands.values_mut() {
            if let Some(style) = style_of(s.owner) {
                // How it was laid is its own; how it is drawn is the owner's
                let (spacing, far, max) =
                    (s.style.spacing, s.style.max_spacing, s.style.max_points);
                s.style = style;
                if !s.live {
                    s.style.spacing = spacing;
                    s.style.max_spacing = far;
                    s.style.max_points = max;
                }
            }
        }
    }

    /// Every ribbon of an owner `gone` holds dropped at once, kept ones
    /// too, as if never laid: a chunk's entities unloading (#2345).
    /// Returns how many ribbons went.
    pub fn forget(&mut self, gone: &dyn Fn(u64) -> bool) -> usize {
        let ids: Vec<u32> = self
            .strands
            .iter()
            .filter(|(_, s)| gone(s.owner))
            .map(|(id, _)| *id)
            .collect();
        for &id in &ids {
            self.remove(id);
        }
        self.live.retain(|owner, _| !gone(*owner));
        self.capped.retain(|owner| !gone(*owner));
        if !ids.is_empty() {
            self.settle_draws();
        }
        ids.len()
    }

    /// The owners whose ribbon began dropping its oldest points at its
    /// `max_points` since the last call (each once a call, in order).
    pub fn take_capped(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.capped)
    }

    /// The arena's size in bytes: what the renderer's buffer holds.
    pub fn arena_bytes(&self) -> usize {
        std::mem::size_of_val(self.arena.as_slice())
    }

    /// Every ribbon gone, kept ones too.
    pub fn clear(&mut self) {
        let ids: Vec<u32> = self.strands.keys().copied().collect();
        for id in ids {
            self.remove(id);
        }
        self.live.clear();
        self.draws.clear();
        self.slots.clear();
    }

    /// Finish the frame: points past their lifetime leave the tails, ended
    /// ribbons with nothing left are dropped, and the frame's draws are
    /// listed.
    pub fn settle(&mut self) {
        let now = self.now;
        let ids: Vec<u32> = self.strands.keys().copied().collect();
        for id in ids {
            let (keep, lifetime, max_points, live) = {
                let s = &self.strands[&id];
                (
                    s.style.keep,
                    s.style.lifetime,
                    s.style.max_points.max(2),
                    s.live,
                )
            };
            if !keep {
                // A point goes once the one after it is past its lifetime
                // too: the tail's last point is the one that has faded out
                loop {
                    let s = &self.strands[&id];
                    let Some(&front) = s.chunks.front() else {
                        break;
                    };
                    let remaining = front.len - front.first;
                    if remaining >= 2 {
                        let next = self.arena[Self::at(front.index, front.first + 1)];
                        if now - next.birth <= lifetime {
                            break;
                        }
                        let s = self.strands.get_mut(&id).expect("held");
                        s.chunks.front_mut().expect("front").first += 1;
                        s.points = s.points.saturating_sub(1);
                    } else if s.chunks.len() >= 2 {
                        // Only the point the next chunk begins with is left
                        self.drop_front(id);
                    } else {
                        break;
                    }
                }
                // An ended ribbon whose last point has faded is gone
                let s = &self.strands[&id];
                let back = *s.chunks.back().expect("a strand has a chunk");
                let newest = self.arena[Self::at(back.index, back.len - 1)];
                if !live && now - newest.birth > lifetime {
                    self.remove(id);
                    continue;
                }
            }
            while self.strands[&id].points > max_points && self.strands[&id].chunks.len() >= 2 {
                let owner = self.strands[&id].owner;
                if !self.capped.contains(&owner) {
                    self.capped.push(owner);
                }
                self.drop_front(id);
            }
        }

        self.settle_draws();
    }

    /// List the frame's draws and their styles from the strands as they are.
    fn settle_draws(&mut self) {
        self.draws.clear();
        self.slots.clear();
        for s in self.strands.values() {
            let slot = self.slots.len() as u32;
            let mut drew = false;
            for c in &s.chunks {
                let n = (c.len - c.first) as u32;
                if n < 2 {
                    continue;
                }
                drew = true;
                self.draws.push(TrailDraw::of(
                    Self::at(c.index, c.first) as u32,
                    n,
                    slot,
                    s.style.blend,
                    &self.shapes[c.index as usize],
                ));
            }
            if drew {
                self.slots.push(s.style);
            }
        }
    }

    /// The arena: every chunk's points, a chunk's unused ones zeroed.
    pub fn points(&self) -> &[TrailPoint] {
        &self.arena
    }

    /// The ranges of points this frame's changes wrote (`start..end`), in
    /// the order written; neighbours are merged.
    pub fn dirty(&self) -> &[(u32, u32)] {
        &self.dirty
    }

    /// Which frame's changes [`dirty`](Self::dirty) holds: one more each
    /// [`begin`](Self::begin). A renderer that missed one uploads all.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The game time of the frame, which the shader ages points against.
    pub fn now(&self) -> f32 {
        self.now
    }

    /// The frame's strips.
    pub fn draws(&self) -> &[TrailDraw] {
        &self.draws
    }

    /// The style of each ribbon a draw names by its `slot`.
    pub fn slots(&self) -> &[TrailStyle] {
        &self.slots
    }

    /// How many ribbons there are, ended ones that still show included.
    pub fn strand_count(&self) -> usize {
        self.strands.len()
    }

    /// How many points every ribbon holds together.
    pub fn point_count(&self) -> usize {
        self.strands.values().map(|s| s.points).sum()
    }

    fn at(chunk: u32, point: u16) -> usize {
        chunk as usize * CHUNK_POINTS + point as usize
    }

    fn start(&mut self, owner: u64, position: [f32; 3], style: &TrailStyle) {
        let id = self.next_id;
        self.next_id += 1;
        let index = self.alloc();
        self.strands.insert(
            id,
            Strand {
                owner,
                style: *style,
                chunks: VecDeque::from([Chunk {
                    index,
                    first: 0,
                    len: 0,
                }]),
                live: true,
                last_dir: [0.0; 3],
                last_laid: position,
                points: 0,
            },
        );
        self.live.insert(owner, id);
        // Its first point, and the head that will leave it
        let now = self.now;
        self.push_point(id, position, [0.0; 3], now);
        self.push_point(id, position, [0.0; 3], now);
    }

    /// Lay a point at the end of a strand, in a new chunk when its last is
    /// full.
    fn push_point(&mut self, id: u32, position: [f32; 3], tangent: [f32; 3], birth: f32) {
        let back = *self.strands[&id]
            .chunks
            .back()
            .expect("a strand has a chunk");
        // The point behind the new one is laid now: its segment is the
        // chunk's for good
        if back.len >= 2 {
            let a = self.arena[Self::at(back.index, back.len - 2)].position;
            let b = self.arena[Self::at(back.index, back.len - 1)].position;
            self.shapes[back.index as usize].lay(a, b);
        }
        if back.len as usize >= CHUNK_POINTS {
            let index = self.alloc();
            let last = self.arena[Self::at(back.index, back.len - 1)];
            // Its first turn is from the last segment of the chunk before
            self.shapes[index as usize].way = self.shapes[back.index as usize].way;
            self.write(index, 0, last);
            self.strands
                .get_mut(&id)
                .expect("held")
                .chunks
                .push_back(Chunk {
                    index,
                    first: 0,
                    len: 1,
                });
        }
        let s = self.strands.get_mut(&id).expect("held");
        let c = s.chunks.back_mut().expect("back");
        let (index, point) = (c.index, c.len);
        c.len += 1;
        s.points += 1;
        self.put(index, point, position, tangent, birth);
    }

    fn put(&mut self, chunk: u32, point: u16, position: [f32; 3], tangent: [f32; 3], birth: f32) {
        self.write(chunk, point, TrailPoint::new(position, tangent, birth));
    }

    fn write(&mut self, chunk: u32, point: u16, p: TrailPoint) {
        let at = Self::at(chunk, point);
        self.arena[at] = p;
        self.shapes[chunk as usize].grow(p.position);
        let (start, end) = (at as u32, at as u32 + 1);
        match self.dirty.last_mut() {
            Some(last) if start <= last.1 && end >= last.0 => {
                last.0 = last.0.min(start);
                last.1 = last.1.max(end);
            }
            _ => self.dirty.push((start, end)),
        }
    }

    fn alloc(&mut self) -> u32 {
        if let Some(index) = self.free.pop() {
            self.shapes[index as usize] = ChunkShape::EMPTY;
            return index;
        }
        let index = (self.arena.len() / CHUNK_POINTS) as u32;
        self.arena
            .resize(self.arena.len() + CHUNK_POINTS, TrailPoint::zeroed());
        self.shapes.push(ChunkShape::EMPTY);
        index
    }

    fn drop_front(&mut self, id: u32) {
        let s = self.strands.get_mut(&id).expect("held");
        if let Some(front) = s.chunks.pop_front() {
            // Its last point lives on as the next chunk's first
            let held = (front.len - front.first) as usize;
            s.points = s.points.saturating_sub(held.saturating_sub(1));
            self.free.push(front.index);
        }
    }

    fn remove(&mut self, id: u32) {
        if let Some(s) = self.strands.remove(&id) {
            self.free.extend(s.chunks.iter().map(|c| c.index));
            if s.live {
                self.live.remove(&s.owner);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> TrailStyle {
        TrailStyle {
            spacing: 1.0,
            max_spacing: 1.0,
            lifetime: 2.0,
            ..Default::default()
        }
    }

    /// Fly `owner` along +X at `speed` for `frames` of `dt`, from `from`.
    fn fly(
        store: &mut TrailStore,
        t: &mut f32,
        x: &mut f32,
        speed: f32,
        dt: f32,
        frames: usize,
        style: &TrailStyle,
    ) {
        for _ in 0..frames {
            *t += dt;
            *x += speed * dt;
            store.begin(*t);
            store.feed(7, [*x, 0.0, 0.0], style);
            store.settle();
        }
    }

    /// Every drawn point, in order, as (x, birth).
    fn drawn(store: &TrailStore) -> Vec<(f32, f32)> {
        let mut out = Vec::new();
        for d in store.draws() {
            for p in &store.points()[d.first as usize..(d.first + d.count) as usize] {
                out.push((p.position[0], p.birth));
            }
        }
        out
    }

    /// A reveal is the drawing's alone: a ribbon flown while one is on is
    /// laid and kept point for point as one flown without, a `clear`
    /// leaves it standing, and only a new store starts at everything.
    #[test]
    fn a_reveal_changes_what_is_drawn_and_nothing_that_is_laid() {
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        let mut plain = TrailStore::new();
        let mut revealed = TrailStore::new();
        assert_eq!(
            revealed.reveal(),
            Reveal::ALL,
            "a scene starts at everything"
        );
        revealed.set_reveal(Reveal::up_to(1.0, 0.5));
        for store in [&mut plain, &mut revealed] {
            let (mut t, mut x) = (0.0, 0.0);
            // Four seconds, two of them past the tail's lifetime
            fly(store, &mut t, &mut x, 100.0, 0.01, 400, &kept);
        }
        assert_eq!(drawn(&plain), drawn(&revealed));
        assert_eq!(plain.point_count(), revealed.point_count());
        assert_eq!(plain.draws(), revealed.draws());
        // What the fragment stage then leaves out: the points past 1 s
        let shown = drawn(&revealed)
            .iter()
            .filter(|p| revealed.reveal().light(p.1).is_some())
            .count();
        assert!((100..=102).contains(&shown), "{shown}");
        revealed.clear();
        assert_eq!(revealed.reveal(), Reveal::up_to(1.0, 0.5));
        revealed.set_reveal(Reveal::ALL);
        assert!(revealed.reveal().is_all());
    }

    /// The sum `trail.wgsl`'s fragment stage does: nothing past `until`,
    /// the peak at it, falling smoothly to 1 a glow before.
    #[test]
    fn a_reveal_cuts_at_its_time_and_glows_towards_it() {
        let all = Reveal::ALL;
        assert_eq!(all.light(0.0), Some(1.0));
        assert_eq!(all.light(1e9), Some(1.0));
        for none in [-1.0, -0.001, f64::NAN, f64::INFINITY] {
            assert!(Reveal::up_to(none, 2.0).is_all(), "{none}");
        }
        assert!(!Reveal::up_to(0.0, 0.0).is_all(), "time 0 is a time");

        let plain = Reveal::up_to(10.0, 0.0);
        assert_eq!(plain.light(10.0), Some(1.0));
        assert_eq!(plain.light(3.0), Some(1.0));
        assert_eq!(plain.light(10.001), None);

        let glow = Reveal::up_to(10.0, 2.0);
        assert_eq!(glow.light(10.0), Some(GLOW_PEAK));
        assert_eq!(glow.light(8.0), Some(1.0));
        assert_eq!(glow.light(2.0), Some(1.0));
        assert_eq!(glow.light(10.5), None);
        // Monotone, and level where it joins the plain ribbon
        let mut last = 1.0;
        for n in 0..=200 {
            let b = 8.0 + n as f32 * 0.01;
            let l = glow.light(b).unwrap();
            assert!(l >= last - 1e-5 && l <= GLOW_PEAK + 1e-5, "{b}: {l}");
            last = l;
        }
        assert!(glow.light(8.05).unwrap() < 1.01, "no step at the join");
        assert_eq!(glow.gpu(), [10.0, 2.0, GLOW_PEAK, 0.0]);
        // A glow that is no number or under 0 is none
        assert_eq!(Reveal::up_to(4.0, -3.0).glow, 0.0);
        assert_eq!(Reveal::up_to(4.0, f64::NAN).glow, 0.0);
    }

    #[test]
    fn a_point_is_laid_each_spacing_and_the_head_follows() {
        let mut store = TrailStore::new();
        let (mut t, mut x) = (0.0, 0.0);
        store.begin(0.0);
        store.feed(7, [0.0; 3], &style());
        store.settle();
        // Ten metres at 0.25 m a frame
        fly(&mut store, &mut t, &mut x, 25.0, 0.01, 40, &style());
        let points = drawn(&store);
        // The start, a point each metre, and the head
        assert_eq!(points.len(), 12, "{points:?}");
        for (n, p) in points.iter().take(11).enumerate() {
            assert!((p.0 - n as f32).abs() < 0.26, "point {n} at {}", p.0);
        }
        let head = points.last().unwrap();
        assert!((head.0 - x).abs() < 1e-4);
        assert!((head.1 - t).abs() < 1e-6, "the head is born now");
        assert_eq!(store.point_count(), 12);
    }

    #[test]
    fn the_tail_leaves_once_past_its_lifetime_and_gives_its_chunks_back() {
        let mut store = TrailStore::new();
        let (mut t, mut x) = (0.0, 0.0);
        // 100 m/s for 6 s: 600 points laid, 2 s of them alive
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 600, &style());
        let points = drawn(&store);
        let oldest = points.first().unwrap();
        // One faded point is kept as the tail's end
        assert!(
            t - oldest.1 > 2.0 && t - oldest.1 < 2.0 + 0.03,
            "{}",
            t - oldest.1
        );
        assert!(t - points[1].1 <= 2.0);
        // About 200 points alive, in four or five chunks, of five ever made
        assert!(
            (198..=204).contains(&store.point_count()),
            "{}",
            store.point_count()
        );
        assert!(
            store.points().len() <= 5 * CHUNK_POINTS,
            "{}",
            store.points().len()
        );
        assert!(store.draws().len() >= 4);
    }

    #[test]
    fn a_chunk_begins_with_the_last_point_of_the_one_before() {
        let mut store = TrailStore::new();
        let (mut t, mut x) = (0.0, 0.0);
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 200, &kept);
        let draws = store.draws().to_vec();
        assert!(draws.len() >= 3);
        for pair in draws.windows(2) {
            let end = (pair[0].first + pair[0].count - 1) as usize;
            let start = pair[1].first as usize;
            assert_eq!(store.points()[end], store.points()[start]);
        }
        // Nothing left, since it is kept
        assert_eq!(drawn(&store).first().unwrap().0, 1.0);
    }

    #[test]
    fn a_straight_run_costs_two_points_and_a_turn_lays_one() {
        let mut store = TrailStore::new();
        let far = TrailStyle {
            spacing: 1.0,
            max_spacing: 500.0,
            keep: true,
            ..style()
        };
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 300, &far);
        // The start, the first segment's point, and the head
        assert_eq!(store.point_count(), 3, "{:?}", drawn(&store));
        // Now turn up the Y axis
        let mut y = 0.0;
        for _ in 0..100 {
            t += 0.01;
            y += 1.0;
            store.begin(t);
            store.feed(7, [x, y, 0.0], &far);
            store.settle();
        }
        // The corner is laid where it was flown, a point after it gives the
        // new way, and the straight after that lays none
        let points = drawn(&store);
        assert_eq!(points.len(), 5, "{points:?}");
        assert_eq!(points[2].0, x, "the corner");
        let corner = store.points()[2].position;
        assert_eq!(corner, [x, 0.0, 0.0]);
    }

    #[test]
    fn a_cut_ends_the_ribbon_and_the_next_feed_begins_another() {
        let mut store = TrailStore::new();
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 50, &style());
        store.cut(7);
        // Put a kilometre away: no ribbon joins the two
        x += 1000.0;
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 50, &style());
        assert_eq!(store.strand_count(), 2);
        let xs: Vec<f32> = drawn(&store).iter().map(|p| p.0).collect();
        let gap = xs.windows(2).filter(|w| w[1] - w[0] > 900.0).count();
        assert_eq!(gap, 1, "one jump, between the two ribbons' draws");
        // The ended one fades and is dropped, its chunk given back
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 250, &style());
        assert_eq!(store.strand_count(), 1);
    }

    #[test]
    fn a_jump_is_a_cut() {
        let mut store = TrailStore::new();
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 20, &style());
        x += 5000.0;
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 20, &style());
        assert_eq!(store.strand_count(), 2);
    }

    #[test]
    fn a_frame_writes_only_what_changed() {
        let mut store = TrailStore::new();
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 500, &kept);
        // A frame that only moves the head: its one point
        t += 0.001;
        x += 0.1;
        store.begin(t);
        store.feed(7, [x, 0.0, 0.0], &kept);
        store.settle();
        let written: u32 = store.dirty().iter().map(|(a, b)| b - a).sum();
        assert_eq!(written, 1, "{:?}", store.dirty());
        // A frame that lays a point: the head, the point behind it, the new head
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 1, &kept);
        let written: u32 = store.dirty().iter().map(|(a, b)| b - a).sum();
        assert!(written <= 4, "{:?}", store.dirty());
    }

    #[test]
    fn an_ended_kept_ribbon_takes_its_owners_brightness() {
        let mut store = TrailStore::new();
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 50, &kept);
        store.cut(7);
        store.begin(t + 10.0);
        let bright = TrailStyle {
            brightness: 4.0,
            spacing: 9.0,
            ..kept
        };
        store.restyle(&|owner| (owner == 7).then_some(bright));
        store.settle();
        assert_eq!(store.slots().len(), 1);
        assert_eq!(store.slots()[0].brightness, 4.0);
        // How it was laid is still its own
        assert_eq!(store.slots()[0].spacing, 1.0);
        store.clear();
        assert_eq!(store.strand_count(), 0);
        assert!(store.draws().is_empty());
    }

    #[test]
    fn the_most_points_a_ribbon_holds_is_its_cap() {
        let mut store = TrailStore::new();
        let capped = TrailStyle {
            keep: true,
            max_points: 200,
            ..style()
        };
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 2000, &capped);
        assert!(
            store.point_count() <= 200 + CHUNK_POINTS,
            "{}",
            store.point_count()
        );
        assert!(store.point_count() >= 200 - CHUNK_POINTS);
        // It says so once, then not again until asked
        assert_eq!(store.take_capped(), vec![7]);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 200, &capped);
        assert_eq!(store.take_capped(), vec![7], "still dropping");
        assert!(store.take_capped().is_empty());
    }

    /// A chunk's entities unloading take their ribbons with them, kept ones
    /// too, at once; another owner's stays as it was.
    #[test]
    fn forgetting_an_owner_drops_its_ribbons_and_no_other() {
        let mut store = TrailStore::new();
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        for n in 0..40 {
            store.begin(n as f32 * 0.1);
            store.feed(1, [n as f32, 0.0, 0.0], &kept);
            store.feed(2, [n as f32, 5.0, 0.0], &kept);
            store.settle();
        }
        let both = store.point_count();
        let draws_of_2 = store.draws().iter().filter(|d| d.slot == 1).count();
        assert_eq!(store.forget(&|owner| owner == 1), 1);
        assert_eq!(store.strand_count(), 1);
        assert_eq!(store.point_count(), both / 2);
        assert_eq!(store.draws().len(), draws_of_2, "listed again at once");
        assert!(store.draws().iter().all(|d| d.slot == 0));
        // Its owner, fed again, starts a new ribbon from nothing
        store.begin(4.0);
        store.feed(1, [0.0, 9.0, 0.0], &kept);
        store.settle();
        assert_eq!(store.strand_count(), 2);
    }

    #[test]
    fn a_laid_points_tangent_is_the_mean_of_its_two_segments() {
        let mut store = TrailStore::new();
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        store.begin(0.0);
        store.feed(1, [0.0; 3], &kept);
        store.begin(0.1);
        store.feed(1, [2.0, 0.0, 0.0], &kept);
        store.begin(0.2);
        store.feed(1, [2.0, 2.0, 0.0], &kept);
        store.settle();
        // Points: start, (2,0,0), (2,2,0), head
        let v = &store.points()[..4];
        assert_eq!(v[1].position, [2.0, 0.0, 0.0]);
        let t = v[1].tangent();
        assert!(
            (t[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3
                && (t[1] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-3,
            "{t:?}"
        );
        // The first point runs the way its one segment does
        assert_eq!(v[0].tangent(), [1.0, 0.0, 0.0]);
    }

    /// A point is 20 bytes, and its packed tangent comes back within a
    /// tenth of a degree of the way it was laid; zero stays zero.
    #[test]
    fn a_point_packs_its_tangent_into_one_word() {
        assert_eq!(std::mem::size_of::<TrailPoint>(), 20);
        assert_eq!(unpack_tangent(pack_tangent([0.0; 3])), [0.0; 3]);
        for t in [
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            unit([0.3, -0.8, 0.52]),
            unit([-0.001, 0.02, -1.0]),
        ] {
            let back = unpack_tangent(pack_tangent(t));
            let angle = dot(t, back).clamp(-1.0, 1.0).acos().to_degrees();
            assert!(angle < 0.1, "{t:?} came back {back:?}, {angle} degrees off");
        }
    }

    /// Every strip knows a box round its points and how far apart they are,
    /// which is what a renderer culls and thins it by.
    #[test]
    fn a_strip_knows_its_box_and_its_step() {
        let mut store = TrailStore::new();
        let kept = TrailStyle {
            keep: true,
            ..style()
        };
        let (mut t, mut x) = (0.0, 0.0);
        fly(&mut store, &mut t, &mut x, 100.0, 0.01, 300, &kept);
        for d in store.draws() {
            for p in &store.points()[d.first as usize..(d.first + d.count) as usize] {
                for i in 0..3 {
                    assert!(d.lo[i] <= p.position[i] && p.position[i] <= d.hi[i]);
                }
            }
            // Spacing 1, flown at 1 m a frame, straight
            assert!(d.step > 0.99 && d.step < 2.01, "{}", d.step);
            assert!(d.turn < 1e-3, "{}", d.turn);
        }
        // A replay's strip, measured from its points, says the same
        let d = store.draws()[1];
        let m = TrailDraw::measured(store.points(), d.first, d.count, d.slot, d.blend);
        assert_eq!((m.lo, m.hi), (d.lo, d.hi));
        assert!((m.step - d.step).abs() < 0.05);

        // Round a circle of radius 21 at 1.05 m a frame, a point each:
        // each segment turns 1/20 of a radian from the last
        let mut store = TrailStore::new();
        for n in 0..300 {
            let a = n as f32 / 20.0;
            store.begin(n as f32 * 0.01);
            store.feed(7, [21.0 * a.cos(), 0.0, 21.0 * a.sin()], &kept);
            store.settle();
        }
        for d in &store.draws()[..store.draws().len() - 1] {
            assert!((d.turn - 0.05).abs() < 0.01, "{}", d.turn);
            // Every 4th point of it bows from the circle by about 4 x 1 x
            // 4 x 0.05 / 8 = 0.1 m: in pixels a metre wide, a tenth of one
            assert!((d.stray(4, 1.0) - 0.1).abs() < 0.03, "{}", d.stray(4, 1.0));
        }
    }

    /// A strip thinned to every `stride`th point keeps its ends, and between
    /// them the points at multiples of the stride in their chunk, so what is
    /// kept stays put as the tail leaves; a stride of 1 keeps every point.
    #[test]
    fn a_thinned_strip_keeps_its_ends_and_the_points_on_its_stride() {
        let kept = |first: u32, count: u32, stride: u32| {
            let d = TrailDraw {
                first,
                count,
                slot: 0,
                blend: TrailBlend::Additive,
                lo: [0.0; 3],
                hi: [0.0; 3],
                step: 1.0,
                turn: 0.0,
            };
            let (next, n) = d.thinned(stride);
            let last = first + count - 1;
            // As trail.wgsl picks them
            (0..n)
                .map(|j| match j {
                    0 => first,
                    j => (first + next + (j - 1) * stride).min(last),
                })
                .collect::<Vec<u32>>()
        };
        let base = 3 * CHUNK_POINTS as u32;
        assert_eq!(kept(base, 64, 1), (base..base + 64).collect::<Vec<_>>());
        assert_eq!(kept(base, 10, 4), vec![base, base + 4, base + 8, base + 9]);
        // The tail moved on two points: the ones kept between are the same
        assert_eq!(
            kept(base + 2, 8, 4),
            vec![base + 2, base + 4, base + 8, base + 9]
        );
        // Ends on a multiple: not drawn twice
        assert_eq!(kept(base, 9, 4), vec![base, base + 4, base + 8]);
        assert_eq!(kept(base + 5, 2, 8), vec![base + 5, base + 6]);
        assert_eq!(kept(base, 64, 32), vec![base, base + 32, base + 63]);
    }
}
