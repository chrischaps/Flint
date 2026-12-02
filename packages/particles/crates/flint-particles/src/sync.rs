//! Bridges ECS `particle_emitter` / `particle_effect` components to the
//! simulation, and packs alive particles for the GPU.
//!
//! Instances live in `BTreeMap`s keyed by entity or detached handle, so
//! iteration — and therefore draw order and RNG consumption — is
//! deterministic frame to frame and run to run (ADR 0068).

use crate::effect::{EmitterDef, ParticleEffect, PrewarmDef};
use crate::emitter::{EmitterConfig, EmitterState, SortMode};
use crate::particle::ParticleInstance;
use crate::sim::{apply_spawn_requests, step_emitter, EmitterFrame, SpawnRequest, IDENTITY};
use flint_core::components as comp;
use flint_core::project::{AssetKind, Project};
use flint_core::toml_util::toml_f32;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

/// Default cap on alive particles across every emitter.
pub const DEFAULT_BUDGET: usize = 100_000;

/// The step a prewarm runs at (#1728): the one `flint render --particle-time`
/// and a capture take, so a prewarmed instance is the state that many
/// seconds of fixed-step play leave, whatever the host's frame rate.
pub const PREWARM_DT: f32 = 1.0 / 60.0;

/// Where an instance's emitters came from.
#[derive(Clone, Debug)]
pub enum EffectSource {
    /// A single inline `particle_emitter` component.
    Inline,
    /// A registered `*.particles.toml` effect.
    Asset(Arc<ParticleEffect>),
}

/// Identifies one live effect instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InstanceKey {
    Entity(EntityId),
    Detached(u64),
}

impl InstanceKey {
    pub fn entity(self) -> Option<EntityId> {
        match self {
            InstanceKey::Entity(id) => Some(id),
            InstanceKey::Detached(_) => None,
        }
    }
}

/// One effect placed in the world: N emitter states sharing a transform.
pub struct EffectInstance {
    pub source: EffectSource,
    /// Effect name (asset) or entity name (inline).
    pub name: String,
    pub emitters: Vec<EmitterState>,
    pub position: [f32; 3],
    pub prev_position: [f32; 3],
    pub velocity: [f32; 3],
    pub basis: [[f32; 3]; 3],
    pub transform_scale: f32,
    pub effect_scale: f32,
    pub emission_scale: f32,
    /// Effect-level play flag (component `playing || autoplay`).
    pub playing: bool,
    pub seed: u32,
    /// Hash of the source component table; re-resolved only when it changes.
    pub fingerprint: u64,
    /// Optional per-effect alive cap.
    pub budget: Option<usize>,
    /// Drawn on ticks (#873): `position` is where the carrier was drawn
    /// when its tick began, so particles are born there and not along the
    /// jump to the next drawing, while `live_position` is where the world
    /// has it now, which the emitter's velocity is taken from.
    held: bool,
    live_position: [f32; 3],
    live_prev: [f32; 3],
    has_prev: bool,
    spawn_requests: Vec<SpawnRequest>,
    deferred_requests: Vec<SpawnRequest>,
    /// Seconds each emitter has already run when the instance first
    /// appears (#1728, [`prewarm_plan`]); empty or all zero for none.
    prewarm: Vec<f32>,
    /// The plan hasn't run yet: it runs when the instance is placed (or
    /// restarted), before its first frame.
    prewarm_pending: bool,
    /// While a prewarm runs, the steps each emitter sits out before its own
    /// prewarm begins, so each starts its own seconds before the end.
    prewarm_wait: Vec<u32>,
    /// The seconds a prewarm ran: the instance's clock (what noise is
    /// sampled at) runs this far ahead of the system's, so it goes on
    /// exactly as an instance placed that long earlier would.
    time_offset: f32,
}

/// Seconds each emitter of an instance prewarms (#1728): its own `prewarm`
/// (`true` its longest lifetime), else `effect`'s (`true` the longest of
/// every emitter's), else none. A sub-emitter's target runs at least as long
/// as the emitter that feeds it, so a parent's children are never frozen.
pub fn prewarm_plan(configs: &[EmitterConfig], effect: Option<PrewarmDef>) -> Vec<f32> {
    let longest = configs.iter().map(|c| c.lifetime_max).fold(0.0, f32::max);
    let mut plan: Vec<f32> = configs
        .iter()
        .map(|c| match c.prewarm {
            Some(p) => p.seconds(c.lifetime_max),
            None => effect.map_or(0.0, |p| p.seconds(longest)),
        })
        .collect();
    for _ in 0..configs.len() {
        let mut changed = false;
        for (i, c) in configs.iter().enumerate() {
            for sub in [&c.on_death, &c.on_birth].into_iter().flatten() {
                if let Some(j) = configs.iter().position(|t| t.name == sub.emitter) {
                    if plan[j] < plan[i] {
                        plan[j] = plan[i];
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    plan
}

impl EffectInstance {
    pub fn new(source: EffectSource, name: String, configs: Vec<EmitterConfig>, seed: u32) -> Self {
        let mut emitters: Vec<EmitterState> = configs
            .into_iter()
            .enumerate()
            .map(|(i, cfg)| EmitterState::with_seed(cfg, mix_seed(seed, i as u32)))
            .collect();
        resolve_sub_emitter_targets(&mut emitters);
        let playing = emitters.iter().any(|e| e.config.starts_playing());
        let budget = match &source {
            EffectSource::Asset(fx) => fx.budget.map(|b| b as usize),
            EffectSource::Inline => None,
        };
        let effect_prewarm = match &source {
            EffectSource::Asset(fx) => fx.prewarm,
            EffectSource::Inline => None,
        };
        let configs: Vec<EmitterConfig> = emitters.iter().map(|e| e.config.clone()).collect();
        let prewarm = prewarm_plan(&configs, effect_prewarm);
        let prewarm_pending = prewarm.iter().any(|s| *s > 0.0);
        Self {
            source,
            name,
            emitters,
            position: [0.0; 3],
            prev_position: [0.0; 3],
            velocity: [0.0; 3],
            basis: IDENTITY,
            transform_scale: 1.0,
            effect_scale: 1.0,
            emission_scale: 1.0,
            playing,
            seed,
            fingerprint: 0,
            budget,
            held: false,
            live_position: [0.0; 3],
            live_prev: [0.0; 3],
            has_prev: false,
            spawn_requests: Vec::new(),
            deferred_requests: Vec::new(),
            prewarm,
            prewarm_pending,
            prewarm_wait: Vec::new(),
            time_offset: 0.0,
        }
    }

    /// Prewarm with `over` in place of the effect's own `prewarm` (the
    /// `particle_effect` component's, or `play_effect`'s): emitters naming
    /// their own keep theirs. Before the instance is placed.
    pub fn set_prewarm(&mut self, over: PrewarmDef) {
        let configs: Vec<EmitterConfig> = self.emitters.iter().map(|e| e.config.clone()).collect();
        self.prewarm = prewarm_plan(&configs, Some(over));
        self.prewarm_pending = self.prewarm.iter().any(|s| *s > 0.0);
    }

    /// Seconds each emitter prewarms (#1728).
    pub fn prewarm_seconds(&self) -> &[f32] {
        &self.prewarm
    }

    /// Whether a prewarm is waiting for the instance to be placed.
    pub fn prewarm_pending(&self) -> bool {
        self.prewarm_pending
    }

    /// How far the instance's clock runs ahead of the system's: the seconds
    /// its prewarm ran.
    pub fn time_offset(&self) -> f32 {
        self.time_offset
    }

    /// Run the pending prewarm (#1728): its seconds at [`PREWARM_DT`],
    /// through [`step`](Self::step), as play would have run them from
    /// `time` (the system's clock now) that much earlier. `budget` is the
    /// system's and `others` what every other instance has alive, so the
    /// caps bind as they would in play; sub-emitters fire as in play. Each
    /// emitter starts its own seconds before the end. An instance that
    /// isn't playing has nothing to warm, and doesn't.
    pub fn run_prewarm(&mut self, time: f32, budget: usize, others: usize) {
        if !std::mem::take(&mut self.prewarm_pending) || !self.playing {
            return;
        }
        let steps: Vec<u32> = self
            .prewarm
            .iter()
            .map(|s| (s / PREWARM_DT).round().max(0.0) as u32)
            .collect();
        let n = steps.iter().copied().max().unwrap_or(0);
        if n == 0 {
            return;
        }
        flint_core::scope!("particles::prewarm", n);
        self.prewarm_wait = steps.iter().map(|s| n - s).collect();
        let mut t = time;
        for _ in 0..n {
            t += PREWARM_DT;
            let mut left = budget.saturating_sub(others + self.alive());
            self.step(PREWARM_DT, t, &mut left);
        }
        self.prewarm_wait.clear();
        self.time_offset = t - time;
    }

    pub fn alive(&self) -> usize {
        self.emitters.iter().map(|e| e.pool.alive_count()).sum()
    }

    pub fn capacity(&self) -> usize {
        self.emitters.iter().map(|e| e.pool.capacity()).sum()
    }

    /// Any emitter still emitting?
    pub fn any_emitter_playing(&self) -> bool {
        self.emitters.iter().any(|e| e.playing)
    }

    /// Start (restarting every emitter's timeline) or stop emission.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        for e in &mut self.emitters {
            if playing {
                e.restart();
            } else {
                e.playing = false;
            }
        }
    }

    /// Restart timelines and drop every alive particle.
    pub fn reset(&mut self) {
        for e in &mut self.emitters {
            e.pool.clear();
            e.restart();
            e.playing = e.config.starts_playing();
            e.rng = crate::rand::ParticleRng::new(0);
        }
        // Re-seed deterministically.
        for (i, e) in self.emitters.iter_mut().enumerate() {
            e.rng = crate::rand::ParticleRng::new(mix_seed(self.seed, i as u32));
        }
        self.spawn_requests.clear();
        self.deferred_requests.clear();
        self.has_prev = false;
        // A restart is a new start: warm again
        self.time_offset = 0.0;
        self.prewarm_pending = self.prewarm.iter().any(|s| *s > 0.0);
    }

    /// Move the instance (detached effects, editors).
    pub fn set_transform(&mut self, position: [f32; 3], basis: [[f32; 3]; 3], scale: f32) {
        self.held = false;
        self.live_position = position;
        if !self.has_prev {
            self.prev_position = position;
            self.live_prev = position;
        }
        self.position = position;
        self.basis = basis;
        self.transform_scale = scale;
    }

    /// Place an instance whose carrier is drawn on ticks (#873): it emits
    /// from `held` (and `basis`, `scale`, the held drawing's), born at that
    /// one point rather than along the step between two drawings, and
    /// moves at the speed `live` (where the world has it) says, so
    /// `inherit_velocity` sees the smooth motion, not a jump each tick.
    pub fn set_held_transform(
        &mut self,
        held: [f32; 3],
        live: [f32; 3],
        basis: [[f32; 3]; 3],
        scale: f32,
    ) {
        self.set_transform(held, basis, scale);
        self.held = true;
        self.live_position = live;
        if !self.has_prev {
            self.live_prev = live;
        }
    }

    /// Whether the last transform was a held one.
    pub fn is_held(&self) -> bool {
        self.held
    }

    fn frame(&self, time: f32) -> EmitterFrame {
        EmitterFrame {
            position: self.position,
            prev_position: self.prev_position,
            velocity: self.velocity,
            held: self.held,
            basis: self.basis,
            transform_scale: self.transform_scale,
            effect_scale: self.effect_scale,
            emission_scale: self.emission_scale,
            time,
        }
    }

    /// Advance every emitter by `dt`, resolving sub-emitter requests once.
    /// `time` is the system's clock; the instance samples its own, that
    /// plus the seconds its prewarm ran.
    pub fn step(&mut self, dt: f32, time: f32, global_budget_left: &mut usize) {
        let time = time + self.time_offset;
        if self.has_prev && dt > 0.0 {
            // From the live positions: held or not, the world moves smoothly
            self.velocity = [
                (self.live_position[0] - self.live_prev[0]) / dt,
                (self.live_position[1] - self.live_prev[1]) / dt,
                (self.live_position[2] - self.live_prev[2]) / dt,
            ];
        } else {
            self.velocity = [0.0; 3];
            if !self.has_prev {
                self.prev_position = self.position;
                self.live_prev = self.live_position;
            }
        }
        let frame = self.frame(time);

        // Effective budget: global, further capped by the per-effect one.
        let mut budget_left = match self.budget {
            Some(b) => (*global_budget_left).min(b.saturating_sub(self.alive())),
            None => *global_budget_left,
        };
        let before = budget_left;

        // Requests deferred from last frame spawn first (bounded recursion).
        let deferred = std::mem::take(&mut self.deferred_requests);
        let mut fresh = Vec::new();
        apply_spawn_requests(
            &mut self.emitters,
            &deferred,
            &frame,
            dt,
            &mut budget_left,
            &mut fresh,
        );

        self.spawn_requests.clear();
        for (i, em) in self.emitters.iter_mut().enumerate() {
            // An emitter whose prewarm hasn't begun sits this step out
            if let Some(w) = self.prewarm_wait.get_mut(i) {
                if *w > 0 {
                    *w -= 1;
                    continue;
                }
            }
            step_emitter(
                em,
                i,
                &frame,
                dt,
                &mut budget_left,
                &mut self.spawn_requests,
            );
        }
        let requests = std::mem::take(&mut self.spawn_requests);
        let mut next = fresh;
        apply_spawn_requests(
            &mut self.emitters,
            &requests,
            &frame,
            dt,
            &mut budget_left,
            &mut next,
        );
        self.deferred_requests = next;

        *global_budget_left = global_budget_left.saturating_sub(before - budget_left);

        self.prev_position = self.position;
        self.live_prev = self.live_position;
        self.has_prev = true;
    }
}

fn resolve_sub_emitter_targets(emitters: &mut [EmitterState]) {
    let names: Vec<String> = emitters.iter().map(|e| e.config.name.clone()).collect();
    for e in emitters.iter_mut() {
        e.on_death_target = e
            .config
            .on_death
            .as_ref()
            .and_then(|s| names.iter().position(|n| *n == s.emitter));
        e.on_birth_target = e
            .config
            .on_birth
            .as_ref()
            .and_then(|s| names.iter().position(|n| *n == s.emitter));
        e.on_life_target = e
            .config
            .on_life
            .as_ref()
            .and_then(|s| names.iter().position(|n| *n == s.emitter));
    }
}

/// splitmix-style mixing so neighbouring seeds/indices diverge fully.
pub fn mix_seed(seed: u32, salt: u32) -> u32 {
    let mut z = seed ^ salt.wrapping_mul(0x9E37_79B9) ^ 0x6A09_E667;
    z = (z ^ (z >> 16)).wrapping_mul(0x7FEB_352D);
    z = (z ^ (z >> 15)).wrapping_mul(0x846C_A68B);
    z ^= z >> 16;
    if z == 0 {
        1
    } else {
        z
    }
}

/// Stable per-entity salt. Entity *ids* come from a process-wide counter
/// and scene entities load in hash-map order, so ids differ run to run;
/// names do not. FNV-1a over the name keeps headless snapshots reproducible.
fn entity_salt(world: &FlintWorld, id: EntityId) -> u32 {
    match world.get_name(id) {
        Some(name) if !name.is_empty() => fnv1a(name.as_bytes()),
        _ => {
            let v = id.0;
            ((v & 0xFFFF_FFFF) as u32) ^ ((v >> 32) as u32)
        }
    }
}

pub fn fnv1a(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in bytes {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// One emitter's draw, borrowed from the packed frame (`crate::frame`).
pub use crate::frame::ParticleDraw;
use crate::frame::{FrameDraw, ParticleFrame};

/// The project and scene directory effects are searched from.
struct EffectSearch {
    project: Project,
    scene_dir: PathBuf,
}

/// Manages effect instances, syncing between ECS components and simulation
pub struct ParticleSync {
    effects: HashMap<String, Arc<ParticleEffect>>,
    states: BTreeMap<EntityId, EffectInstance>,
    detached: BTreeMap<u64, EffectInstance>,
    budget: usize,
    time: f32,
    /// The last pack: every alive particle and each emitter's draw, what
    /// the package lends the renderer's frame (#1738).
    frame: ParticleFrame,
    order_scratch: Vec<usize>,
    warned_missing: HashSet<String>,
    /// Inline emitters whose table didn't resolve when first seen, with the
    /// fingerprint of that table: they emit nothing, said once, until the
    /// table changes (#690).
    rejected: HashMap<EntityId, u64>,
    /// Where effects were searched for, so a missing one can say where
    /// (set by `load_particle_effects_from_world`; ADR 0114).
    search: Option<EffectSearch>,
    /// Where held emitters emit from (#873).
    hold: EmitterHold,
}

/// The emitters carried by entities drawn on ticks (`motion_hold`, #405):
/// each keeps the world matrix its carrier had when the tick began, as the
/// renderer keeps the carrier's own, on the same clock. Live particles are
/// effects, not drawings: once born they move smoothly.
#[derive(Debug, Default)]
struct EmitterHold {
    /// The post time the host stamped (`flint_ecs::motion_hold::post_time`);
    /// `None` until one does, and then nothing is held.
    time: Option<f32>,
    /// `[post_process] motion_hold`: the rate of an emitter whose carriers
    /// name none.
    whole: f32,
    /// Per emitter entity: (tick, rate, the matrix kept on it).
    kept: HashMap<EntityId, (i64, f32, [[f32; 4]; 4])>,
}

impl EmitterHold {
    /// The matrix `id` emits from this step: `live` on the first step of a
    /// tick (and kept), the kept one for the rest of it; `None` when it
    /// isn't held.
    fn matrix(
        &mut self,
        world: &FlintWorld,
        id: EntityId,
        live: [[f32; 4]; 4],
    ) -> Option<[[f32; 4]; 4]> {
        use flint_ecs::motion_hold::{held_rate, tick};
        let time = self.time?;
        let Some(rate) = held_rate(world, id, self.whole) else {
            self.kept.remove(&id);
            return None;
        };
        let now = tick(time, rate)?;
        match self.kept.get(&id) {
            Some(&(t, r, m)) if t == now && r == rate => Some(m),
            _ => {
                self.kept.insert(id, (now, rate, live));
                Some(live)
            }
        }
    }
}

impl Default for ParticleSync {
    fn default() -> Self {
        Self::new()
    }
}

impl ParticleSync {
    pub fn new() -> Self {
        Self {
            effects: HashMap::new(),
            states: BTreeMap::new(),
            detached: BTreeMap::new(),
            budget: DEFAULT_BUDGET,
            time: 0.0,
            frame: ParticleFrame::default(),
            order_scratch: Vec::new(),
            warned_missing: HashSet::new(),
            rejected: HashMap::new(),
            search: None,
            hold: EmitterHold::default(),
        }
    }

    // ----- Motion on twos (#873) -----

    /// Stamp the game time emitters on held entities hold against: the
    /// same seconds the host stamps the renderer with
    /// (`SceneRenderer::set_motion_time`), so an emitter steps on the frames
    /// its carrier's drawing does. A sync never stamped holds nothing.
    pub fn set_motion_time(&mut self, seconds: f64) {
        self.hold.time = Some(flint_ecs::motion_hold::post_time(seconds));
    }

    /// The whole-frame rate (`[post_process] motion_hold`, 0 for none): an
    /// emitter whose carriers name no `motion_hold` rate is held at it.
    pub fn set_motion_hold(&mut self, whole: f32) {
        self.hold.whole = whole;
    }

    /// Whether `entity`'s instance emitted from a held transform last sync.
    pub fn is_held(&self, entity: EntityId) -> bool {
        self.states
            .get(&entity)
            .is_some_and(EffectInstance::is_held)
    }

    // ----- Effects registry -----

    /// Register (or replace) a named effect. Live instances of a replaced
    /// effect are rebuilt on the next `sync_from_world`.
    pub fn register_effect(&mut self, effect: Arc<ParticleEffect>) {
        let name = effect.name.clone();
        self.effects.insert(name.clone(), effect);
        self.warned_missing.remove(&name);
        // Force re-resolution of any instance using this effect.
        for inst in self.states.values_mut() {
            if let EffectSource::Asset(fx) = &inst.source {
                if fx.name == name {
                    inst.fingerprint = 0;
                }
            }
        }
    }

    pub fn effect(&self, name: &str) -> Option<&Arc<ParticleEffect>> {
        self.effects.get(name)
    }

    /// Remember the project and scene directory the effects were loaded
    /// for. Kept across [`clear`](Self::clear); the next load replaces it.
    pub fn set_search(&mut self, project: Project, scene_dir: PathBuf) {
        self.search = Some(EffectSearch { project, scene_dir });
    }

    /// Why `name` is not a registered effect, for a warning: every path the
    /// one resolver tried (ADR 0114), or the file it found that didn't
    /// register under that name.
    pub fn missing_effect_report(&self, name: &str) -> String {
        let Some(search) = &self.search else {
            return format!("particle effect '{name}' not found (no effects were loaded)");
        };
        match search
            .project
            .resolve(AssetKind::Particles, name, &search.scene_dir)
        {
            Err(not_found) => not_found.to_string(),
            Ok(path) => format!(
                "particle effect '{name}' is not loaded, though {} exists: either it failed to \
                 load, or the `name` in the file is not '{name}' (an effect is known by the \
                 `name` it gives itself)",
                flint_core::project::shown(&path)
            ),
        }
    }

    pub fn effect_names(&self) -> Vec<&str> {
        let mut v: Vec<&str> = self.effects.keys().map(String::as_str).collect();
        v.sort_unstable();
        v
    }

    pub fn effects(&self) -> &HashMap<String, Arc<ParticleEffect>> {
        &self.effects
    }

    // ----- Budget -----

    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget.max(1);
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    /// Simulation time (sum of `dt`s since the last clear).
    pub fn time(&self) -> f32 {
        self.time
    }

    // ----- Lifecycle -----

    /// Clear all instances, effects and buffers for a scene transition.
    pub fn clear(&mut self) {
        self.states.clear();
        self.detached.clear();
        self.effects.clear();
        self.frame.clear();
        self.warned_missing.clear();
        self.rejected.clear();
        self.hold.kept.clear();
        self.time = 0.0;
    }

    /// Drop instances and particles but keep registered effects (editors
    /// re-simulating from t = 0).
    pub fn clear_instances(&mut self) {
        self.states.clear();
        self.rejected.clear();
        self.detached.clear();
        self.frame.clear();
        self.time = 0.0;
    }

    /// Restart every instance's timeline from zero and kill all particles.
    pub fn restart_all(&mut self) {
        for inst in self.states.values_mut().chain(self.detached.values_mut()) {
            inst.reset();
        }
        self.time = 0.0;
        self.run_prewarms();
    }

    // ----- World sync -----

    /// Scan the world for `particle_emitter` and `particle_effect`
    /// components. Creates instances for new entities, re-resolves configs
    /// whose TOML changed, updates transforms, and drops despawned entities.
    pub fn sync_from_world(&mut self, world: &FlintWorld) {
        flint_core::scope!("particles::sync");
        let mut seen: HashSet<EntityId> = HashSet::new();

        // Inline emitters.
        for &entity_id in world.entities_with_component(comp::PARTICLE_EMITTER) {
            let Some(components) = world.get_components(entity_id) else {
                continue;
            };
            let Some(table) = components
                .get(comp::PARTICLE_EMITTER)
                .and_then(|v| v.as_table())
            else {
                continue;
            };
            seen.insert(entity_id);
            let fp = fingerprint_table(table);

            if let Some(inst) = self.states.get_mut(&entity_id) {
                if inst.fingerprint != fp {
                    // A table that doesn't resolve leaves the emitter as it
                    // was, said once per edit (#690)
                    if let Some(cfg) = inline_config(world, entity_id, table, true) {
                        apply_inline_config(inst, cfg);
                    }
                    inst.fingerprint = fp;
                }
            } else {
                if self.rejected.get(&entity_id) == Some(&fp) {
                    continue;
                }
                let Some(cfg) = inline_config(world, entity_id, table, false) else {
                    self.rejected.insert(entity_id, fp);
                    continue;
                };
                self.rejected.remove(&entity_id);
                let name = world.get_name(entity_id).unwrap_or("").to_string();
                let seed = mix_seed(0xDEAD_BEEF, entity_salt(world, entity_id));
                let mut inst = EffectInstance::new(EffectSource::Inline, name, vec![cfg], seed);
                inst.fingerprint = fp;
                self.states.insert(entity_id, inst);
            }
            Self::apply_world_transform(
                world,
                &mut self.hold,
                entity_id,
                self.states.get_mut(&entity_id).unwrap(),
            );
        }

        // Effect references.
        for &entity_id in world.entities_with_component(comp::PARTICLE_EFFECT) {
            let Some(components) = world.get_components(entity_id) else {
                continue;
            };
            let Some(table) = components
                .get(comp::PARTICLE_EFFECT)
                .and_then(|v| v.as_table())
            else {
                continue;
            };
            let effect_name = table
                .get("effect")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if effect_name.is_empty() {
                continue;
            }
            let fp = fingerprint_table(table);
            let params = EffectParams::from_table(table);

            let needs_create = match self.states.get(&entity_id) {
                Some(inst) => {
                    let same_effect =
                        matches!(&inst.source, EffectSource::Asset(fx) if fx.name == effect_name);
                    !same_effect || inst.fingerprint == 0
                }
                None => true,
            };

            if needs_create {
                let Some(fx) = self.effects.get(&effect_name).cloned() else {
                    if self.warned_missing.insert(effect_name.clone()) {
                        tracing::warn!("{}", self.missing_effect_report(&effect_name));
                    }
                    continue;
                };
                let configs = match fx.resolve_all() {
                    Ok(c) => c,
                    Err(e) => {
                        if self.warned_missing.insert(effect_name.clone()) {
                            tracing::warn!(
                                "particle_effect '{}' failed to resolve: {e}",
                                effect_name
                            );
                        }
                        continue;
                    }
                };
                let base_seed = if params.seed != 0 {
                    params.seed
                } else if fx.seed != 0 {
                    fx.seed
                } else {
                    0xDEAD_BEEF
                };
                let seed = mix_seed(base_seed, entity_salt(world, entity_id));
                let mut inst = EffectInstance::new(
                    EffectSource::Asset(fx),
                    effect_name.clone(),
                    configs,
                    seed,
                );
                inst.effect_scale = params.scale;
                inst.emission_scale = params.emission_scale;
                inst.fingerprint = fp;
                if let Some(p) = params.prewarm {
                    inst.set_prewarm(p);
                }
                if !params.playing {
                    inst.set_playing(false);
                }
                self.states.insert(entity_id, inst);
            } else if let Some(inst) = self.states.get_mut(&entity_id) {
                if inst.fingerprint != fp {
                    inst.effect_scale = params.scale;
                    inst.emission_scale = params.emission_scale;
                    if params.playing != inst.playing {
                        inst.set_playing(params.playing);
                    }
                    inst.fingerprint = fp;
                }
            }
            seen.insert(entity_id);
            if let Some(inst) = self.states.get_mut(&entity_id) {
                Self::apply_world_transform(world, &mut self.hold, entity_id, inst);
            }
        }

        // Remove states for despawned entities
        self.states.retain(|id, _| seen.contains(id));
        self.rejected.retain(|id, _| seen.contains(id));
        self.hold.kept.retain(|id, _| seen.contains(id));

        // New instances are placed now: warm them before their first frame
        self.run_prewarms();
    }

    /// Run every instance's pending prewarm (#1728), entities then detached,
    /// each against the budget the others leave it.
    fn run_prewarms(&mut self) {
        let pending: Vec<InstanceKey> = self
            .instances()
            .filter(|(_, inst)| inst.prewarm_pending)
            .map(|(key, _)| key)
            .collect();
        for key in pending {
            let mine = self.instance(key).map_or(0, EffectInstance::alive);
            let others = self.total_alive() - mine;
            let (time, budget) = (self.time, self.budget);
            if let Some(inst) = self.instance_mut(key) {
                inst.run_prewarm(time, budget, others);
            }
        }
    }

    fn apply_world_transform(
        world: &FlintWorld,
        hold: &mut EmitterHold,
        id: EntityId,
        inst: &mut EffectInstance,
    ) {
        // From where the frame draws it: an emitter on a body physics moves
        // goes with the body as drawn between steps (#1683)
        if let Some(m) = world.drawn_matrix(id) {
            match hold.matrix(world, id, m) {
                Some(held) => {
                    let (pos, basis, scale) = decompose(&held);
                    let live = [m[3][0], m[3][1], m[3][2]];
                    inst.set_held_transform(pos, live, basis, scale);
                }
                None => {
                    let (pos, basis, scale) = decompose(&m);
                    inst.set_transform(pos, basis, scale);
                }
            }
        }
    }

    // ----- Simulation -----

    /// Run particle simulation for all instances
    pub fn update(&mut self, dt: f32) {
        flint_core::scope!("particles::simulate", self.instance_count());
        self.time += dt;
        let total: usize = self.total_alive();
        let mut budget_left = self.budget.saturating_sub(total);
        let time = self.time;
        for inst in self.states.values_mut() {
            inst.step(dt, time, &mut budget_left);
        }
        let mut finished = Vec::new();
        for (handle, inst) in self.detached.iter_mut() {
            inst.step(dt, time, &mut budget_left);
            if !inst.any_emitter_playing() && inst.alive() == 0 {
                finished.push(*handle);
            }
        }
        for h in finished {
            self.detached.remove(&h);
        }
    }

    /// Pack alive particles into the instance buffer for GPU upload.
    /// `camera_pos` enables back-to-front sorting; call after `update()`.
    pub fn pack_instances(&mut self, camera_pos: Option<[f32; 3]>) {
        flint_core::scope!("particles::pack", self.instance_count());
        // The draws' slots are filled again in place (their strings' room
        // kept), so a steady frame allocates nothing
        self.frame.instances.clear();
        let mut drawn = 0usize;

        let mut scratch = std::mem::take(&mut self.order_scratch);
        let all = self
            .states
            .iter()
            .map(|(id, inst)| (InstanceKey::Entity(*id), inst))
            .chain(
                self.detached
                    .iter()
                    .map(|(h, inst)| (InstanceKey::Detached(*h), inst)),
            );

        for (key, inst) in all {
            let sort_key = camera_pos.map_or(0.0, |c| dist2(c, inst.position).sqrt());
            for (ei, em) in inst.emitters.iter().enumerate() {
                let count = em.pool.alive_count();
                if count == 0 {
                    continue;
                }
                let cfg = &em.config;
                let alive = em.pool.alive_slice();
                let to_world = |p: [f32; 3]| -> [f32; 3] {
                    if cfg.world_space {
                        p
                    } else {
                        let q = if cfg.local_axes {
                            mul3(&inst.basis, p)
                        } else {
                            p
                        };
                        [
                            q[0] + inst.position[0],
                            q[1] + inst.position[1],
                            q[2] + inst.position[2],
                        ]
                    }
                };

                scratch.clear();
                scratch.extend(0..count);
                match (cfg.sort, camera_pos) {
                    (SortMode::BackToFront, Some(cam)) => {
                        scratch.sort_by(|&a, &b| {
                            let da = dist2(cam, to_world(alive[a].position));
                            let db = dist2(cam, to_world(alive[b].position));
                            db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
                        });
                    }
                    (SortMode::YoungestFirst, _) => scratch.sort_by(|&a, &b| {
                        alive[a]
                            .age
                            .partial_cmp(&alive[b].age)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    }),
                    (SortMode::OldestFirst, _) => scratch.sort_by(|&a, &b| {
                        alive[b]
                            .age
                            .partial_cmp(&alive[a].age)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    }),
                    _ => {}
                }

                let start = self.frame.instances.len();
                for &i in &scratch {
                    let p = &alive[i];
                    let mut instance = p.instance(cfg.frames_x, cfg.frames_y, cfg.stretch);
                    if !cfg.world_space {
                        let w = to_world(p.position);
                        instance.pos_size[0] = w[0];
                        instance.pos_size[1] = w[1];
                        instance.pos_size[2] = w[2];
                        if cfg.local_axes {
                            // Simulated in the entity's axes (#1725): the
                            // stretch turns with the position.
                            let v = &mut instance.vel_stretch;
                            let t = mul3(&inst.basis, [v[0], v[1], v[2]]);
                            v[..3].copy_from_slice(&t);
                        }
                    }
                    self.frame.instances.push(instance);
                }
                let draw = FrameDraw {
                    entity_id: key.entity(),
                    emitter_index: ei,
                    first: start as u32,
                    count: count as u32,
                    blend_mode: cfg.blend_mode,
                    frames_x: cfg.frames_x,
                    frames_y: cfg.frames_y,
                    sort_key,
                    soft_distance: cfg.soft_distance,
                    fade_near: cfg.fade_near,
                    fade_far: cfg.fade_far,
                    lighting: cfg.lighting,
                    fog: cfg.fog,
                    stretch: cfg.stretch,
                    emitter_name: String::new(),
                    texture: String::new(),
                };
                match self.frame.draws.get_mut(drawn) {
                    Some(slot) => {
                        let FrameDraw {
                            emitter_name,
                            texture,
                            ..
                        } = std::mem::replace(slot, draw);
                        slot.emitter_name = emitter_name;
                        slot.texture = texture;
                    }
                    None => self.frame.draws.push(draw),
                }
                let slot = &mut self.frame.draws[drawn];
                slot.emitter_name.clone_from(&cfg.name);
                slot.texture.clone_from(&cfg.texture);
                drawn += 1;
            }
        }
        self.frame.draws.truncate(drawn);
        self.order_scratch = scratch;
    }

    /// Get the packed instance data
    pub fn instance_data(&self) -> &[ParticleInstance] {
        &self.frame.instances
    }

    /// The last pack as one frame: what the package lends the renderer
    /// (its render feature's input, #1738) and a capture keeps.
    pub fn frame(&self) -> &ParticleFrame {
        &self.frame
    }

    /// Draw data for each emitter that has alive particles, in deterministic
    /// instance order, borrowed from [`frame`](Self::frame).
    pub fn draw_data(&self) -> Vec<ParticleDraw<'_>> {
        self.frame.iter().collect()
    }

    // ----- Script / panel controls -----

    /// Queue a burst on every emitter of an entity's effect (script command)
    pub fn queue_burst(&mut self, entity_id: EntityId, count: u32) {
        if let Some(inst) = self.states.get_mut(&entity_id) {
            for e in &mut inst.emitters {
                e.pending_burst += count;
            }
        }
    }

    /// Start or stop an entity's effect without touching its component.
    pub fn set_playing(&mut self, entity_id: EntityId, playing: bool) {
        if let Some(inst) = self.states.get_mut(&entity_id) {
            inst.set_playing(playing);
        }
    }

    /// Spawn a detached, one-shot instance of a registered effect at
    /// `position`. Returns `false` if the effect is unknown.
    pub fn spawn_effect(&mut self, handle: u64, name: &str, position: [f32; 3]) -> bool {
        self.spawn_effect_prewarmed(handle, name, position, None)
    }

    /// [`spawn_effect`](Self::spawn_effect), prewarmed by `prewarm` in place
    /// of the effect's own key when given (`play_effect`'s fifth argument,
    /// #1728). The prewarm runs here, so the effect's first frame is warm.
    pub fn spawn_effect_prewarmed(
        &mut self,
        handle: u64,
        name: &str,
        position: [f32; 3],
        prewarm: Option<PrewarmDef>,
    ) -> bool {
        let Some(fx) = self.effects.get(name).cloned() else {
            return false;
        };
        let configs = match fx.resolve_all() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("play_effect('{name}') failed: {e}");
                return false;
            }
        };
        let base = if fx.seed != 0 { fx.seed } else { 0xDEAD_BEEF };
        let seed = mix_seed(base, (handle as u32) ^ ((handle >> 32) as u32));
        let mut inst =
            EffectInstance::new(EffectSource::Asset(fx), name.to_string(), configs, seed);
        inst.set_transform(position, IDENTITY, 1.0);
        inst.set_playing(true);
        if let Some(p) = prewarm {
            inst.set_prewarm(p);
        }
        self.detached.insert(handle, inst);
        self.run_prewarms();
        true
    }

    /// Stop emission on a detached instance; its particles finish naturally.
    pub fn stop_effect(&mut self, handle: u64) {
        if let Some(inst) = self.detached.get_mut(&handle) {
            inst.set_playing(false);
        }
    }

    /// Adjust a detached instance. Supported params: `emission_scale`,
    /// `scale`, `playing` (> 0.5), `x`/`y`/`z` (position).
    pub fn set_effect_param(&mut self, handle: u64, param: &str, value: f64) -> bool {
        let Some(inst) = self.detached.get_mut(&handle) else {
            return false;
        };
        set_param(inst, param, value)
    }

    /// Same parameter surface for entity-bound instances (panels).
    pub fn set_instance_param(&mut self, key: InstanceKey, param: &str, value: f64) -> bool {
        match self.instance_mut(key) {
            Some(inst) => set_param(inst, param, value),
            None => false,
        }
    }

    // ----- Introspection -----

    pub fn instance(&self, key: InstanceKey) -> Option<&EffectInstance> {
        match key {
            InstanceKey::Entity(id) => self.states.get(&id),
            InstanceKey::Detached(h) => self.detached.get(&h),
        }
    }

    pub fn instance_mut(&mut self, key: InstanceKey) -> Option<&mut EffectInstance> {
        match key {
            InstanceKey::Entity(id) => self.states.get_mut(&id),
            InstanceKey::Detached(h) => self.detached.get_mut(&h),
        }
    }

    /// Every live instance in deterministic order (entities, then detached).
    pub fn instances(&self) -> impl Iterator<Item = (InstanceKey, &EffectInstance)> {
        self.states
            .iter()
            .map(|(id, inst)| (InstanceKey::Entity(*id), inst))
            .chain(
                self.detached
                    .iter()
                    .map(|(h, inst)| (InstanceKey::Detached(*h), inst)),
            )
    }

    pub fn instances_mut(&mut self) -> impl Iterator<Item = (InstanceKey, &mut EffectInstance)> {
        self.states
            .iter_mut()
            .map(|(id, inst)| (InstanceKey::Entity(*id), inst))
            .chain(
                self.detached
                    .iter_mut()
                    .map(|(h, inst)| (InstanceKey::Detached(*h), inst)),
            )
    }

    /// Number of live effect instances (entities + detached).
    pub fn instance_count(&self) -> usize {
        self.states.len() + self.detached.len()
    }

    /// Number of tracked emitters across all instances
    pub fn emitter_count(&self) -> usize {
        self.instances().map(|(_, i)| i.emitters.len()).sum()
    }

    /// Total alive particles across all emitters
    pub fn total_alive(&self) -> usize {
        self.instances().map(|(_, i)| i.alive()).sum()
    }

    /// Texture names referenced by every live instance and registered effect.
    pub fn texture_names(&self) -> Vec<String> {
        let mut names: HashSet<String> = HashSet::new();
        for (_, inst) in self.instances() {
            for e in &inst.emitters {
                if !e.config.texture.is_empty() {
                    names.insert(e.config.texture.clone());
                }
            }
        }
        for fx in self.effects.values() {
            for e in &fx.emitters {
                if !e.texture.is_empty() {
                    names.insert(e.texture.clone());
                }
            }
        }
        let mut v: Vec<String> = names.into_iter().collect();
        v.sort();
        v
    }

    /// Test/editor hook: insert an instance bound to an entity id directly.
    pub fn insert_instance(&mut self, entity_id: EntityId, inst: EffectInstance) {
        self.states.insert(entity_id, inst);
    }
}

fn set_param(inst: &mut EffectInstance, param: &str, value: f64) -> bool {
    match param {
        "emission_scale" => inst.emission_scale = value.max(0.0) as f32,
        "scale" => inst.effect_scale = value.max(0.0) as f32,
        "playing" => inst.set_playing(value > 0.5),
        "x" => inst.position[0] = value as f32,
        "y" => inst.position[1] = value as f32,
        "z" => inst.position[2] = value as f32,
        _ => return false,
    }
    true
}

/// Apply a re-parsed inline config, preserving play-state edges the way
/// scripts expect (`start_emitter` / `stop_emitter` flip `playing`).
/// The config an inline `particle_emitter` table gives, warning by the
/// entity's name about every key it doesn't read and about a value that
/// doesn't resolve (#690). `None` for the second: the caller keeps the
/// emitter it has (`has_previous`) or makes none, never a default emitter.
fn inline_config(
    world: &FlintWorld,
    entity_id: EntityId,
    table: &toml::value::Table,
    has_previous: bool,
) -> Option<EmitterConfig> {
    let who = || match world.get_name(entity_id) {
        Some(name) => format!("particle_emitter on '{name}'"),
        None => format!("particle_emitter on entity {}", entity_id.raw()),
    };
    for problem in EmitterDef::unknown_key_problems(table) {
        tracing::warn!("{}: {problem}; it is ignored", who());
    }
    match EmitterConfig::from_toml(table) {
        Ok(cfg) => Some(cfg),
        Err(problem) => {
            let kept = if has_previous {
                "the emitter keeps its last good settings"
            } else {
                "the emitter emits nothing until it is fixed"
            };
            tracing::warn!("{}: {problem}; {kept}", who());
            None
        }
    }
}

fn apply_inline_config(inst: &mut EffectInstance, cfg: EmitterConfig) {
    let Some(em) = inst.emitters.first_mut() else {
        return;
    };
    let was = em.config.starts_playing();
    let now = cfg.starts_playing();
    // An edit doesn't warm a placed emitter again; a restart takes the new plan
    inst.prewarm = prewarm_plan(std::slice::from_ref(&cfg), None);
    em.replace_config(cfg);
    if now && !was {
        em.restart();
        inst.playing = true;
    } else if !now && was {
        em.playing = false;
        inst.playing = false;
    }
}

/// `particle_effect` component fields.
struct EffectParams {
    playing: bool,
    scale: f32,
    seed: u32,
    emission_scale: f32,
    /// In place of the effect's own `prewarm` (#1728).
    prewarm: Option<PrewarmDef>,
}

impl EffectParams {
    fn from_table(t: &toml::value::Table) -> Self {
        let playing = t.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
        let autoplay = t.get("autoplay").and_then(|v| v.as_bool()).unwrap_or(true);
        Self {
            playing: playing || autoplay,
            scale: t.get("scale").and_then(toml_f32).unwrap_or(1.0).max(0.0),
            seed: t
                .get("seed")
                .and_then(|v| v.as_integer())
                .map(|i| i as u32)
                .unwrap_or(0),
            emission_scale: t
                .get("emission_scale")
                .and_then(toml_f32)
                .unwrap_or(1.0)
                .max(0.0),
            prewarm: t.get("prewarm").and_then(prewarm_value),
        }
    }
}

/// A `prewarm` value as TOML gives it: `true`/`false` or a number of seconds.
pub fn prewarm_value(v: &toml::Value) -> Option<PrewarmDef> {
    match v {
        toml::Value::Boolean(b) => Some(PrewarmDef::Longest(*b)),
        other => toml_f32(other).map(PrewarmDef::Seconds),
    }
}

/// Order-independent structural hash of a TOML table (floats by bit pattern).
pub fn fingerprint_table(table: &toml::value::Table) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_table(table, &mut h);
    let v = h.finish();
    if v == 0 {
        1
    } else {
        v
    }
}

fn hash_table<H: Hasher>(table: &toml::value::Table, h: &mut H) {
    let mut keys: Vec<&String> = table.keys().collect();
    keys.sort();
    keys.len().hash(h);
    for k in keys {
        k.hash(h);
        hash_value(&table[k], h);
    }
}

fn hash_value<H: Hasher>(v: &toml::Value, h: &mut H) {
    match v {
        toml::Value::String(s) => {
            0u8.hash(h);
            s.hash(h);
        }
        toml::Value::Integer(i) => {
            1u8.hash(h);
            i.hash(h);
        }
        toml::Value::Float(f) => {
            2u8.hash(h);
            f.to_bits().hash(h);
        }
        toml::Value::Boolean(b) => {
            3u8.hash(h);
            b.hash(h);
        }
        toml::Value::Datetime(d) => {
            4u8.hash(h);
            d.to_string().hash(h);
        }
        toml::Value::Array(a) => {
            5u8.hash(h);
            a.len().hash(h);
            for x in a {
                hash_value(x, h);
            }
        }
        toml::Value::Table(t) => {
            6u8.hash(h);
            hash_table(t, h);
        }
    }
}

/// Split a column-major 4×4 into translation, unit rotation basis and
/// uniform scale (mean column length).
pub fn decompose(m: &[[f32; 4]; 4]) -> ([f32; 3], [[f32; 3]; 3], f32) {
    let pos = [m[3][0], m[3][1], m[3][2]];
    let mut basis = IDENTITY;
    let mut scale_sum = 0.0;
    for c in 0..3 {
        let col = [m[c][0], m[c][1], m[c][2]];
        let len = (col[0] * col[0] + col[1] * col[1] + col[2] * col[2]).sqrt();
        if len > 1e-8 {
            basis[c] = [col[0] / len, col[1] / len, col[2] / len];
            scale_sum += len;
        } else {
            scale_sum += 1.0;
        }
    }
    (pos, basis, scale_sum / 3.0)
}

#[inline]
fn mul3(b: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        b[0][0] * v[0] + b[1][0] * v[1] + b[2][0] * v[2],
        b[0][1] * v[0] + b[1][1] * v[1] + b[2][1] * v[2],
        b[0][2] * v[0] + b[1][2] * v[1] + b[2][2] * v[2],
    ]
}

#[inline]
fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emitter::Burst;

    fn burst_cfg(n: u32) -> EmitterConfig {
        EmitterConfig {
            emission_rate: 0.0,
            max_particles: 64,
            lifetime_min: 100.0,
            lifetime_max: 100.0,
            bursts: vec![Burst {
                time: 0.0,
                count_min: n,
                count_max: n,
                cycles: 1,
                interval: 0.0,
                probability: 1.0,
            }],
            ..Default::default()
        }
    }

    fn world_with_emitter(extra: &str) -> (FlintWorld, EntityId) {
        let mut world = FlintWorld::new();
        // Pinned id: `spawn` draws from a process-wide counter, and seeds
        // derive from the entity id.
        let id = EntityId(4242);
        world.spawn_with_id(id, "fx").unwrap();
        let table: toml::Value = toml::from_str(&format!(
            "emission_rate = 0.0\nburst_count = 5\nlifetime_min = 100.0\nlifetime_max = 100.0\n{extra}"
        ))
        .unwrap();
        world
            .set_component(id, comp::PARTICLE_EMITTER, table)
            .unwrap();
        let tf: toml::Value = toml::from_str("position = [1.0, 2.0, 3.0]").unwrap();
        world.set_component(id, comp::TRANSFORM, tf).unwrap();
        (world, id)
    }

    /// A walker under `motion_hold { rate = 12 }` carrying a torch that
    /// emits one still particle a step, and a lamp beside it that isn't
    /// held. Both move 1 m along x a frame.
    fn walker_and_lamp() -> (FlintWorld, EntityId, EntityId, EntityId) {
        let mut world = FlintWorld::new();
        let walker = EntityId(5001);
        let torch = EntityId(5002);
        let lamp = EntityId(5003);
        world.spawn_with_id(walker, "walker").unwrap();
        world.spawn_with_id(torch, "torch").unwrap();
        world.spawn_with_id(lamp, "lamp").unwrap();
        world.set_parent(torch, walker).unwrap();
        let hold: toml::Value = toml::from_str("rate = 12.0").unwrap();
        world
            .set_component(walker, comp::MOTION_HOLD, hold)
            .unwrap();
        let flame: toml::Value = toml::from_str(
            "emission_rate = 60.0\nspeed_min = 0.0\nspeed_max = 0.0\n\
             gravity = [0.0, 0.0, 0.0]\ninherit_velocity = 1.0\n\
             lifetime_min = 100.0\nlifetime_max = 100.0\nmax_particles = 256",
        )
        .unwrap();
        for id in [torch, lamp] {
            world
                .set_component(id, comp::PARTICLE_EMITTER, flame.clone())
                .unwrap();
        }
        put(&mut world, torch, 0.0);
        (world, walker, torch, lamp)
    }

    fn put(world: &mut FlintWorld, id: EntityId, x: f32) {
        let tf: toml::Value = toml::from_str(&format!("position = [{x}, 0.0, 0.0]")).unwrap();
        world.set_component(id, comp::TRANSFORM, tf).unwrap();
    }

    /// #873: an emitter carried by a held entity emits from where the
    /// carrier was drawn when its tick began (x = 0, 5, 10 at 12 a second
    /// on 60 Hz frames), never from between two drawings, while one beside
    /// it emits all along its path. Velocity is the world's, held or not.
    #[test]
    fn a_held_emitter_emits_from_its_drawing() {
        let (mut world, walker, torch, lamp) = walker_and_lamp();
        let mut sync = ParticleSync::new();
        let mut drawn = Vec::new();
        for frame in 0..12 {
            put(&mut world, walker, frame as f32);
            put(&mut world, lamp, frame as f32);
            sync.set_motion_time(frame as f64 / 60.0);
            sync.sync_from_world(&world);
            sync.update(1.0 / 60.0);
            drawn.push(sync.instance(InstanceKey::Entity(torch)).unwrap().position[0]);
            if frame > 0 {
                let v = sync.instance(InstanceKey::Entity(torch)).unwrap().velocity;
                assert!((v[0] - 60.0).abs() < 1e-3, "frame {frame}: {v:?}");
            }
        }
        assert_eq!(
            drawn,
            [0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 5.0, 5.0, 5.0, 5.0, 10.0, 10.0]
        );
        assert!(sync.is_held(torch) && !sync.is_held(lamp));
        // Every flame was born on a drawing (and inherited the smooth 60 m/s,
        // so it has moved on since: subtract that)
        let born = |id: EntityId| -> Vec<f32> {
            let inst = sync.instance(InstanceKey::Entity(id)).unwrap();
            inst.emitters[0]
                .pool
                .alive_slice()
                .iter()
                .map(|p| p.position[0] - p.velocity[0] * p.age)
                .collect()
        };
        let torch_born = born(torch);
        assert!(!torch_born.is_empty());
        for x in &torch_born {
            let nearest = (x / 5.0).round() * 5.0;
            assert!((x - nearest).abs() < 1e-2, "born at {x}: {torch_born:?}");
        }
        // The lamp's were born all along its way
        let between = born(lamp)
            .iter()
            .filter(|x| ((*x / 5.0).round() * 5.0 - *x).abs() > 0.5)
            .count();
        assert!(between > 0, "{:?}", born(lamp));
    }

    /// A sync no host stamped holds nothing, and a branch at `rate = 0`
    /// moves smoothly under a held parent.
    #[test]
    fn an_unstamped_or_released_emitter_moves_smoothly() {
        let (mut world, walker, torch, _) = walker_and_lamp();
        let mut sync = ParticleSync::new();
        for frame in 0..4 {
            put(&mut world, walker, frame as f32);
            sync.sync_from_world(&world);
            assert_eq!(
                sync.instance(InstanceKey::Entity(torch)).unwrap().position[0],
                frame as f32
            );
        }
        let smooth: toml::Value = toml::from_str("rate = 0.0").unwrap();
        world
            .set_component(torch, comp::MOTION_HOLD, smooth)
            .unwrap();
        for frame in 4..8 {
            put(&mut world, walker, frame as f32);
            sync.set_motion_time(frame as f64 / 60.0);
            sync.sync_from_world(&world);
            assert!(!sync.is_held(torch));
            assert_eq!(
                sync.instance(InstanceKey::Entity(torch)).unwrap().position[0],
                frame as f32
            );
        }
    }

    #[test]
    fn pack_instances_produces_correct_count() {
        let mut sync = ParticleSync::new();
        let inst = EffectInstance::new(EffectSource::Inline, "a".into(), vec![burst_cfg(5)], 1);
        sync.insert_instance(EntityId(1), inst);
        sync.update(1.0 / 60.0);
        sync.pack_instances(None);
        assert_eq!(sync.instance_data().len(), 5);
        assert_eq!(sync.draw_data().len(), 1);
        assert_eq!(sync.draw_data()[0].entity_id, Some(EntityId(1)));
    }

    #[test]
    fn sync_discovers_and_reparses_only_on_change() {
        let (mut world, id) = world_with_emitter("");
        let mut sync = ParticleSync::new();
        sync.sync_from_world(&world);
        assert_eq!(sync.emitter_count(), 1);
        let fp = sync.instance(InstanceKey::Entity(id)).unwrap().fingerprint;
        assert_eq!(
            sync.instance(InstanceKey::Entity(id)).unwrap().position,
            [1.0, 2.0, 3.0]
        );

        sync.sync_from_world(&world);
        assert_eq!(
            sync.instance(InstanceKey::Entity(id)).unwrap().fingerprint,
            fp
        );

        world
            .set_field(
                id,
                comp::PARTICLE_EMITTER,
                "emission_rate",
                toml::Value::Float(9.0),
            )
            .unwrap();
        sync.sync_from_world(&world);
        let inst = sync.instance(InstanceKey::Entity(id)).unwrap();
        assert_ne!(inst.fingerprint, fp);
        assert_eq!(inst.emitters[0].config.emission_rate, 9.0);

        world.despawn(id).unwrap();
        sync.sync_from_world(&world);
        assert_eq!(sync.emitter_count(), 0);
    }

    /// #690: one bad value set at run time (a string where a curve goes, a
    /// lifetime of zero) leaves a working emitter as it was, where it used
    /// to become the default emitter (10 a second, white dots). The next
    /// good edit applies.
    #[test]
    fn a_bad_edit_keeps_the_last_good_emitter() {
        let (mut world, id) = world_with_emitter("");
        let set = |world: &mut FlintWorld, key: &str, value: toml::Value| {
            world
                .set_field(id, comp::PARTICLE_EMITTER, key, value)
                .unwrap();
        };
        set(&mut world, "emission_rate", toml::Value::Float(50.0));
        let mut sync = ParticleSync::new();
        sync.sync_from_world(&world);
        let rate = |sync: &ParticleSync| {
            sync.instance(InstanceKey::Entity(id)).unwrap().emitters[0]
                .config
                .emission_rate
        };
        assert_eq!(rate(&sync), 50.0);

        set(&mut world, "color", toml::Value::String("red".into()));
        sync.sync_from_world(&world);
        assert_eq!(rate(&sync), 50.0, "a bad curve reset the emitter");
        let lifetime = sync.instance(InstanceKey::Entity(id)).unwrap().emitters[0]
            .config
            .lifetime_max;
        assert_eq!(lifetime, 100.0);

        // Fixed, and a second key edited with it: both apply
        world
            .get_components_mut(id)
            .unwrap()
            .get_mut(comp::PARTICLE_EMITTER)
            .and_then(|v| v.as_table_mut())
            .unwrap()
            .remove("color");
        set(&mut world, "emission_rate", toml::Value::Float(20.0));
        sync.sync_from_world(&world);
        assert_eq!(rate(&sync), 20.0);

        set(&mut world, "lifetime_max", toml::Value::Float(0.0));
        set(&mut world, "lifetime_min", toml::Value::Float(0.0));
        sync.sync_from_world(&world);
        assert_eq!(rate(&sync), 20.0, "a zero lifetime reset the emitter");
    }

    /// #690: an emitter whose table is bad when first seen emits nothing
    /// (never the default emitter) until the table is fixed.
    #[test]
    fn a_bad_first_table_makes_no_emitter_until_fixed() {
        let (mut world, id) = world_with_emitter("shape = \"donut\"");
        let mut sync = ParticleSync::new();
        sync.sync_from_world(&world);
        sync.sync_from_world(&world);
        assert!(sync.instance(InstanceKey::Entity(id)).is_none());
        assert_eq!(sync.emitter_count(), 0);

        world
            .set_field(
                id,
                comp::PARTICLE_EMITTER,
                "shape",
                toml::Value::String("sphere".into()),
            )
            .unwrap();
        sync.sync_from_world(&world);
        assert_eq!(sync.emitter_count(), 1);
    }

    #[test]
    fn stop_and_start_edges_follow_component_flags() {
        let (mut world, id) = world_with_emitter("autoplay = false\nplaying = true");
        let mut sync = ParticleSync::new();
        sync.sync_from_world(&world);
        sync.update(0.1);
        assert_eq!(sync.total_alive(), 5);
        world
            .set_field(
                id,
                comp::PARTICLE_EMITTER,
                "playing",
                toml::Value::Boolean(false),
            )
            .unwrap();
        sync.sync_from_world(&world);
        assert!(!sync.instance(InstanceKey::Entity(id)).unwrap().emitters[0].playing);
        world
            .set_field(
                id,
                comp::PARTICLE_EMITTER,
                "playing",
                toml::Value::Boolean(true),
            )
            .unwrap();
        sync.sync_from_world(&world);
        sync.update(0.1);
        assert_eq!(sync.total_alive(), 10, "restart re-fires the burst");
    }

    #[test]
    fn two_syncs_same_seed_are_bit_identical() {
        let run = || {
            let (world, _) = world_with_emitter("spread = 90.0\ndamping = 0.5\nspeed_max = 6.0");
            let mut sync = ParticleSync::new();
            for _ in 0..120 {
                sync.sync_from_world(&world);
                sync.update(1.0 / 60.0);
            }
            sync.pack_instances(Some([0.0, 5.0, 10.0]));
            sync.instance_data().to_vec()
        };
        let a = run();
        let b = run();
        assert!(!a.is_empty());
        assert_eq!(a, b);
    }

    #[test]
    fn budget_caps_total_alive() {
        let mut sync = ParticleSync::new();
        sync.set_budget(12);
        for i in 0..3 {
            let inst =
                EffectInstance::new(EffectSource::Inline, "a".into(), vec![burst_cfg(10)], i);
            sync.insert_instance(EntityId(i as u64 + 1), inst);
        }
        sync.update(1.0 / 60.0);
        assert_eq!(sync.total_alive(), 12);
    }

    /// The fireworks rocket of #1730: it climbs against gravity leaving a
    /// spark every sixth of a metre, and blooms where it dies.
    const ROCKET: &str = r#"
name = "rocket"
seed = 11

[[emitters]]
name = "rocket"
emission_rate = 0.0
max_particles = 1000
lifetime = 1.2
speed = 12.0
spread = 0.0
gravity = [0, -6, 0]
on_life = { emitter = "trail", per_meter = 6 }
on_death = { emitter = "bloom", count = 40 }
bursts = [{ time = 0.0, count = 1 }]

[[emitters]]
name = "trail"
emission_rate = 0.0
max_particles = 10000
lifetime = 10.0
speed = 0.0
gravity = [0, 0, 0]

[[emitters]]
name = "bloom"
emission_rate = 0.0
lifetime = 10.0
speed = 4.0
spread = 180.0
gravity = [0, 0, 0]
"#;

    fn rocket_sync(effect: &str) -> ParticleSync {
        let fx = crate::ParticleEffect::from_toml_str(effect, "rocket.particles.toml").unwrap();
        let mut sync = ParticleSync::new();
        sync.register_effect(std::sync::Arc::new(fx));
        assert!(sync.spawn_effect(1, "rocket", [0.0; 3]));
        sync
    }

    #[test]
    fn a_rocket_draws_its_trail_from_launch_to_bloom_the_same_every_run() {
        let run = || {
            let mut sync = rocket_sync(ROCKET);
            for _ in 0..80 {
                sync.update(1.0 / 60.0);
            }
            let inst = sync.detached.values().next().unwrap();
            let ys = |i: usize| -> Vec<f32> {
                let mut ys: Vec<f32> = inst.emitters[i]
                    .pool
                    .alive_slice()
                    .iter()
                    .map(|p| p.position[1])
                    .collect();
                ys.sort_by(f32::total_cmp);
                ys
            };
            (ys(0), ys(1), inst.emitters[2].pool.alive_count())
        };
        let (rockets, trail, bloom) = run();
        assert!(rockets.is_empty(), "the rocket has burst");
        assert_eq!(bloom, 40);
        // 12 m/s against 6 m/s²: 10.08 m climbed in 1.2 s, at 6 a metre.
        assert!((58..=62).contains(&trail.len()), "{} motes", trail.len());
        assert!(
            trail[0] < 0.2,
            "the trail starts at the launch: {}",
            trail[0]
        );
        let top = *trail.last().unwrap();
        assert!((9.8..=10.1).contains(&top), "and reaches the bloom: {top}");
        for w in trail.windows(2) {
            assert!(w[1] - w[0] < 0.2, "a gap in the trail at {}", w[0]);
        }
        let again = run();
        assert_eq!(again.1, trail, "the same trail every run");
    }

    #[test]
    fn a_thousand_trailing_particles_keep_the_global_cap() {
        let swarm = ROCKET
            .replace("count = 1 }]", "count = 1000 }]")
            .replace("spread = 0.0", "spread = 60.0")
            .replace("per_meter = 6", "rate = 500");
        let mut sync = rocket_sync(&swarm);
        sync.set_budget(5000);
        let mut peak = 0;
        for _ in 0..90 {
            sync.update(1.0 / 60.0);
            assert!(sync.total_alive() <= 5000, "{} alive", sync.total_alive());
            peak = peak.max(sync.total_alive());
        }
        // Half a million trail spawns a second asked for; the cap held.
        assert_eq!(peak, 5000);
    }

    #[test]
    fn pack_back_to_front_sorted() {
        let cfg = EmitterConfig {
            sort: SortMode::BackToFront,
            ..burst_cfg(0)
        };
        let mut inst = EffectInstance::new(EffectSource::Inline, "a".into(), vec![cfg], 1);
        for x in [1.0f32, 5.0, 3.0] {
            let p = inst.emitters[0].pool.spawn().unwrap();
            p.position = [x, 0.0, 0.0];
            p.lifetime = 10.0;
        }
        let mut sync = ParticleSync::new();
        sync.insert_instance(EntityId(1), inst);
        sync.pack_instances(Some([0.0, 0.0, 0.0]));
        let xs: Vec<f32> = sync.instance_data().iter().map(|i| i.pos_size[0]).collect();
        assert_eq!(xs, vec![5.0, 3.0, 1.0]);
    }

    #[test]
    fn local_space_particles_ride_the_emitter() {
        let cfg = EmitterConfig {
            world_space: false,
            speed_min: 0.0,
            speed_max: 0.0,
            gravity: [0.0; 3],
            ..burst_cfg(1)
        };
        let mut inst = EffectInstance::new(EffectSource::Inline, "a".into(), vec![cfg], 1);
        inst.set_transform([10.0, 0.0, 0.0], IDENTITY, 1.0);
        let mut sync = ParticleSync::new();
        sync.insert_instance(EntityId(1), inst);
        sync.update(1.0 / 60.0);
        sync.pack_instances(None);
        assert!((sync.instance_data()[0].pos_size[0] - 10.0).abs() < 1e-4);
        sync.instance_mut(InstanceKey::Entity(EntityId(1)))
            .unwrap()
            .position = [20.0, 0.0, 0.0];
        sync.pack_instances(None);
        assert!((sync.instance_data()[0].pos_size[0] - 20.0).abs() < 1e-4);
    }

    /// #1725: an effect whose emitter sits off to one side, with a vortex,
    /// an attractor and a wind of its own, draws the same swirl however
    /// the entity is turned: each particle of the turned effect is where
    /// the unturned one's is, turned about the entity. In world space the
    /// forces turn with the shape; in local space the draw turns them both.
    #[test]
    fn a_turned_effect_keeps_its_forces_on_its_offset_emitter() {
        // A quarter turn about +Y: x -> -z, z -> x (columns: world = basis · local).
        let quarter = [[0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
        let at = [5.0, 1.0, -2.0];
        for world_space in [true, false] {
            let text = format!(
                r#"
                name = "fountains"
                [[emitters]]
                name = "left"
                world_space = {world_space}
                lifetime = 100.0
                speed = 0.0
                gravity = [0, 0, 0]
                emission_rate = 0.0
                shape = {{ kind = "sphere", radius = 0.6 }}
                shape_offset = [-3, 0, 0]
                bursts = [{{ time = 0.0, count = 24 }}]
                [[emitters.forces]]
                kind = "vortex"
                center = [-3, 0, 0]
                axis = [0, 0, 1]
                strength = 2.0
                [[emitters.forces]]
                kind = "attractor"
                position = [-3, 0, 0]
                strength = 0.5
                radius = 2.0
                [[emitters.forces]]
                kind = "wind"
                velocity = [0, 0.4, 0]
                strength = 0.2
                "#
            );
            let fx = ParticleEffect::from_toml_str(&text, "fountains").unwrap();
            let configs = fx.resolve_all().unwrap();
            assert!(configs[0].local_axes, "assets default to local axes");
            let drawn = |basis: [[f32; 3]; 3]| -> Vec<[f32; 3]> {
                let mut inst =
                    EffectInstance::new(EffectSource::Inline, "f".into(), configs.clone(), 7);
                inst.set_transform(at, basis, 1.0);
                let mut sync = ParticleSync::new();
                sync.insert_instance(EntityId(1), inst);
                for _ in 0..90 {
                    sync.update(1.0 / 60.0);
                }
                sync.pack_instances(None);
                sync.instance_data()
                    .iter()
                    .map(|i| [i.pos_size[0], i.pos_size[1], i.pos_size[2]])
                    .collect()
            };
            let still = drawn(IDENTITY);
            let turned = drawn(quarter);
            assert_eq!(still.len(), 24);
            assert_eq!(turned.len(), 24);
            // The forces did something: the cloud left its birth sphere.
            let centre = [at[0] - 3.0, at[1], at[2]];
            let swirled = still.iter().any(|p| {
                let r = [p[0] - centre[0], p[1] - centre[1], p[2] - centre[2]];
                (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt() > 0.6
            });
            assert!(
                swirled,
                "world_space = {world_space}: nothing moved: {still:?}"
            );
            for (i, (a, b)) in still.iter().zip(&turned).enumerate() {
                let rel = [a[0] - at[0], a[1] - at[1], a[2] - at[2]];
                let want = mul3(&quarter, rel);
                let want = [want[0] + at[0], want[1] + at[1], want[2] + at[2]];
                assert!(
                    (0..3).all(|k| (want[k] - b[k]).abs() < 1e-3),
                    "world_space = {world_space}, particle {i}: turned {b:?}, want {want:?}"
                );
            }
        }
    }

    #[test]
    fn effect_component_spawns_n_emitters_and_detached_effects_expire() {
        let fx = ParticleEffect::from_toml_str(
            "name = \"fx\"\n[[emitters]]\nname = \"a\"\nemission_rate = 0.0\nburst_count = 2\nlifetime = 0.2\n[[emitters]]\nname = \"b\"\nemission_rate = 0.0\nburst_count = 3\nlifetime = 0.2\nduration = 0.1\nlooping = false\n",
            "t",
        )
        .unwrap();
        let mut world = FlintWorld::new();
        let id = world.spawn("holder").unwrap();
        let comp_val: toml::Value = toml::from_str("effect = \"fx\"\nscale = 2.0").unwrap();
        world
            .set_component(id, comp::PARTICLE_EFFECT, comp_val)
            .unwrap();

        let mut sync = ParticleSync::new();
        sync.sync_from_world(&world);
        assert_eq!(sync.emitter_count(), 0, "unknown effect is skipped");
        sync.register_effect(Arc::new(fx));
        sync.sync_from_world(&world);
        assert_eq!(sync.emitter_count(), 2);
        assert_eq!(
            sync.instance(InstanceKey::Entity(id)).unwrap().effect_scale,
            2.0
        );
        sync.update(1.0 / 60.0);
        assert_eq!(sync.total_alive(), 5);

        assert!(sync.spawn_effect(7, "fx", [1.0, 1.0, 1.0]));
        assert!(!sync.spawn_effect(8, "missing", [0.0; 3]));
        sync.update(1.0 / 60.0);
        assert_eq!(sync.instance_count(), 2);
        sync.stop_effect(7);
        for _ in 0..30 {
            sync.update(0.1);
        }
        assert_eq!(
            sync.instance_count(),
            1,
            "detached instance removed once silent and empty"
        );
    }

    #[test]
    fn fingerprint_stable_and_sensitive() {
        let a: toml::value::Table =
            toml::from_str("x = 1.0\ny = [1, 2]\nz = { k = \"v\" }").unwrap();
        let b: toml::value::Table =
            toml::from_str("z = { k = \"v\" }\ny = [1, 2]\nx = 1.0").unwrap();
        let c: toml::value::Table =
            toml::from_str("x = 1.5\ny = [1, 2]\nz = { k = \"v\" }").unwrap();
        assert_eq!(fingerprint_table(&a), fingerprint_table(&b));
        assert_ne!(fingerprint_table(&a), fingerprint_table(&c));
    }

    #[test]
    fn decompose_extracts_rotation_and_scale() {
        // 90° about Y, uniform scale 2, translated.
        let m = [
            [0.0, 0.0, -2.0, 0.0],
            [0.0, 2.0, 0.0, 0.0],
            [2.0, 0.0, 0.0, 0.0],
            [1.0, 2.0, 3.0, 1.0],
        ];
        let (pos, basis, scale) = decompose(&m);
        assert_eq!(pos, [1.0, 2.0, 3.0]);
        assert!((scale - 2.0).abs() < 1e-6);
        assert!((basis[0][2] + 1.0).abs() < 1e-6);
    }
}
