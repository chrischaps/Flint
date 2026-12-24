//! A streamed tile's trees as entities by patch near the camera (#1974).
//!
//! A tile's `[[scatter]]` can place thousands of meshed trees, but a tree
//! whose rule has an `impostor` draws as a mesh only within its reach
//! (`distance + fade`, times the renderer's draw-distance scale): past it
//! the mesh is dithered away and its card, which the impostor feature
//! draws from the placements with no entity (#1892), is the whole tree. So
//! a streamed tile keeps its trees as a [`Forest`]: its placements grouped
//! in [`PATCH`] squares, and only the patches within reach of the camera
//! spawned, their trunks' colliders with them. A patch comes in
//! [`PATCH_LEAD`] metres before its nearest tree is in reach, which is the
//! frames the budget has to spawn it, and goes [`PATCH_KEEP`] metres past
//! that, so a camera along the line doesn't spawn and despawn it each
//! frame.
//!
//! A patch already within reach when it is wanted (a cut, or a tile that
//! arrived late) is **late** and spawned whole that frame: a hitch once,
//! never a tree missing near the camera. A rule with no impostor draws its
//! meshes at every distance, so its trees are in a patch with no reach,
//! always in while the tile is, spawned a share a frame as every tree was
//! before (whole on the tile underfoot).
//!
//! A point a script holds (#1990, #2268) wants its patches as the camera
//! does, as a camera whose trees' reach is the hold's radius: a patch with
//! a tree within the radius is late, spawned whole the frame its tile is
//! in (a body may stand there already), one within [`PATCH_LEAD`] more
//! comes under the budget, and it goes [`PATCH_KEEP`] past that. So a body
//! put at a held point meets the trunks round it a kilometre from the
//! camera, where every tree is otherwise its card, and a hold with no
//! forest round it spawns nothing.

use crate::player::hold::HeldPoint;
use crate::scatter::{ModelAssets, Placement};
use crate::spec::TerrainSpec;
use flint_core::components as comp;
use flint_core::EntityId;
use flint_ecs::FlintWorld;

/// The side of a patch, metres. Smaller patches follow the reach's circle
/// more closely (fewer trees spawned past it) at more patches to test: a
/// 2048 m tile is 32 x 32 of them, a few microseconds a frame.
pub const PATCH: f32 = 64.0;

/// Metres before its nearest tree's reach a patch is wanted: the budget's
/// lead. At 40 m/s a camera takes over a second to cross it, and a patch's
/// trees come in a few frames.
pub const PATCH_LEAD: f32 = 64.0;

/// Metres past where it is wanted a spawned patch stays.
pub const PATCH_KEEP: f32 = 32.0;

/// A tile's trees, by patch: what is spawned of each, and what to spawn.
pub(super) struct Forest {
    /// Its rules: what [`crate::scatter::spawn`] reads of each tree's.
    spec: TerrainSpec,
    /// Every tree that spawns, each patch's together; `model` the
    /// entity's `model.asset`.
    trees: Vec<Placement>,
    patches: Vec<Patch>,
}

struct Patch {
    /// World x and z of its trees, first corner to last.
    min: [f32; 2],
    max: [f32; 2],
    /// Metres from a tree within which its mesh draws (before the draw
    /// distance scale); infinite: always.
    reach: f32,
    /// Its trees in [`Forest::trees`].
    first: usize,
    end: usize,
    /// Its trees spawned.
    ids: Vec<EntityId>,
    /// Of its trees, how many are spawned (or left out: a name taken).
    next: usize,
}

/// A tree that spawns, where its patch is decided: its reach and its place
/// in the world.
struct Grouped {
    tree: Placement,
    id: Option<EntityId>,
    reach: f32,
    at: [f32; 2],
}

impl Patch {
    /// Metres in plan from (x, z) to its nearest tree's place.
    fn distance(&self, x: f32, z: f32) -> f32 {
        let dx = (self.min[0] - x).max(x - self.max[0]).max(0.0);
        let dz = (self.min[1] - z).max(z - self.max[1]).max(0.0);
        (dx * dx + dz * dz).sqrt()
    }

    fn always(&self) -> bool {
        self.reach.is_infinite()
    }
}

/// What a patch is to a camera `distance` metres from it, its reach times
/// `scale`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Want {
    /// Spawned, or to be.
    In { late: bool },
    /// Despawned, or never spawned.
    Out,
    /// As it is: in the band between coming and going.
    Keep,
}

/// [`Want`] for a patch whose trees reach `reach` (infinite: always in),
/// `distance` from the camera, at the draw distance `scale`, on a tile
/// that is `underfoot` (where a patch with no reach is late, as every tree
/// of the tile under the camera was).
pub(super) fn want(reach: f32, distance: f32, scale: f32, underfoot: bool) -> Want {
    if reach.is_infinite() {
        return Want::In { late: underfoot };
    }
    let reach = reach * scale;
    if distance <= reach {
        Want::In { late: true }
    } else if distance <= reach + PATCH_LEAD {
        Want::In { late: false }
    } else if distance <= reach + PATCH_LEAD + PATCH_KEEP {
        Want::Keep
    } else {
        Want::Out
    }
}

/// [`Want`] for a patch `distance` metres from a point held with `radius`:
/// [`want`]'s for a camera whose trees reach `radius`, at no draw distance
/// scale (a hold is for bodies, not for what is drawn).
pub(super) fn held_want(radius: f32, distance: f32) -> Want {
    want(radius, distance, 1.0, false)
}

impl Want {
    /// What a patch is to two that weigh it: in if either wants it (late
    /// if either is late), else kept if either keeps it.
    fn or(self, other: Want) -> Want {
        match (self, other) {
            (Want::In { late: a }, Want::In { late: b }) => Want::In { late: a || b },
            (Want::In { late }, _) | (_, Want::In { late }) => Want::In { late },
            (Want::Keep, _) | (_, Want::Keep) => Want::Keep,
            (Want::Out, Want::Out) => Want::Out,
        }
    }
}

/// A patch to spawn this frame: tile, patch, and the order they go in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Wanted {
    pub late: bool,
    pub distance: f32,
    pub tile: usize,
    pub patch: usize,
}

impl Wanted {
    /// Late first (they skip the budget), then nearest first, ties by tile
    /// and patch, so a run spawns in one order.
    pub fn order(a: &Wanted, b: &Wanted) -> std::cmp::Ordering {
        b.late
            .cmp(&a.late)
            .then(a.distance.total_cmp(&b.distance))
            .then(a.tile.cmp(&b.tile))
            .then(a.patch.cmp(&b.patch))
    }
}

/// A rule's reach: `distance + fade` of its impostor, infinite with none.
fn reach_of(spec: &TerrainSpec, rule: usize) -> f32 {
    spec.scatter
        .get(rule)
        .and_then(|r| r.impostor)
        .map_or(f32::INFINITY, |i| i.distance + i.fade.max(0.0))
}

impl Forest {
    /// A streamed tile's placements, none spawned: `origin` is its
    /// entity's position, which its trees stand from. Trees drawn only as
    /// cards spawn nothing and are left out.
    pub fn of(
        spec: &TerrainSpec,
        placements: Vec<Placement>,
        models: &ModelAssets,
        origin: [f32; 3],
    ) -> Self {
        let grouped = placements
            .into_iter()
            .filter(|p| spec.scatter.get(p.rule).is_none_or(|r| r.spawns()))
            .map(|mut tree| {
                tree.model = models.get(&tree.model).to_string();
                Grouped {
                    reach: reach_of(spec, tree.rule),
                    at: [origin[0] + tree.position[0], origin[2] + tree.position[2]],
                    id: None,
                    tree,
                }
            })
            .collect();
        Self::grouped(spec.clone(), grouped)
    }

    /// The trees `terrain` (named `name`, standing at `origin`) already has
    /// spawned (`ids`, its scattered children: the bind's, or a rebuild's),
    /// read back from their components, each patch spawned whole. A tree
    /// whose `lod` was taken off (its model has no impostor) reaches
    /// everywhere, as does one whose rule its name doesn't name. Its rock
    /// (a piece or a rule's mesh, by `spec`'s `[[rock]]`) is no tree and
    /// is left out: a tile's rock comes and goes with the tile, not by
    /// patch (#2279).
    pub fn adopt(
        world: &FlintWorld,
        name: &str,
        spec: Option<&TerrainSpec>,
        origin: [f32; 3],
        ids: &[EntityId],
    ) -> Self {
        let prefix = format!("{name}__");
        let spec = spec.cloned().unwrap_or_else(|| {
            let mut spec = TerrainSpec::default_spec(name);
            spec.scatter.clear();
            spec
        });
        let mut grouped = Vec::with_capacity(ids.len());
        for &id in ids {
            let Some(suffix) = world.get_name(id).and_then(|n| n.strip_prefix(&prefix)) else {
                continue;
            };
            if crate::rock::part_of(&spec.rock, suffix).is_some() {
                continue;
            }
            let transform = world.view(id, comp::TRANSFORM);
            let position = transform.vec3("position", [0.0; 3]);
            let lod = world.view(id, "lod");
            let rule = rule_named(&spec, suffix);
            let reach = match rule {
                Some(rule) if lod.exists() => reach_of(&spec, rule),
                _ => f32::INFINITY,
            };
            grouped.push(Grouped {
                tree: Placement {
                    rule: rule.unwrap_or(usize::MAX),
                    name: suffix.to_string(),
                    model: world.view(id, comp::MODEL).str("asset", "").to_string(),
                    position,
                    yaw: transform.vec3("rotation", [0.0; 3])[1],
                    scale: transform.vec3("scale", [1.0; 3])[0],
                },
                id: Some(id),
                reach,
                at: [origin[0] + position[0], origin[2] + position[2]],
            });
        }
        Self::grouped(spec, grouped)
    }

    /// Trees made into patches: by [`PATCH`] square and reach, in a fixed
    /// order (the squares', then the trees' own).
    fn grouped(spec: TerrainSpec, mut grouped: Vec<Grouped>) -> Self {
        let key = |g: &Grouped| {
            (
                (g.at[1] / PATCH).floor() as i32,
                (g.at[0] / PATCH).floor() as i32,
                g.reach.to_bits(),
            )
        };
        // Stable: within a patch the trees keep their order
        grouped.sort_by_key(key);
        let mut trees = Vec::with_capacity(grouped.len());
        let mut patches: Vec<Patch> = Vec::new();
        let mut last = None;
        for g in grouped {
            let k = key(&g);
            if last != Some(k) {
                last = Some(k);
                patches.push(Patch {
                    min: g.at,
                    max: g.at,
                    reach: g.reach,
                    first: trees.len(),
                    end: trees.len(),
                    ids: Vec::new(),
                    next: 0,
                });
            }
            let patch = patches.last_mut().expect("pushed above");
            for a in 0..2 {
                patch.min[a] = patch.min[a].min(g.at[a]);
                patch.max[a] = patch.max[a].max(g.at[a]);
            }
            patch.end += 1;
            if let Some(id) = g.id {
                patch.ids.push(id);
                patch.next += 1;
            }
            trees.push(g.tree);
        }
        Self {
            spec,
            trees,
            patches,
        }
    }

    /// How many patches it has.
    #[cfg(test)]
    pub fn patches(&self) -> usize {
        self.patches.len()
    }

    /// Its trees spawned now.
    pub fn spawned(&self) -> usize {
        self.patches.iter().map(|p| p.ids.len()).sum()
    }

    /// Every tree spawned, taken: what goes when the tile does.
    pub fn take_ids(&mut self) -> Vec<EntityId> {
        let mut ids = Vec::with_capacity(self.spawned());
        for patch in &mut self.patches {
            ids.append(&mut patch.ids);
            patch.next = 0;
        }
        ids
    }

    /// Each patch weighed for a camera at (`x`, `z`) and draw distance
    /// `scale`, and for each of `holds` ([`held_want`]): those none wants
    /// go, their trees moved to `leaving`; those one wants (and not yet
    /// whole) are pushed onto `wanted` as tile `tile`'s, at the distance
    /// of the nearest that wants them.
    #[allow(clippy::too_many_arguments)]
    pub fn weigh(
        &mut self,
        tile: usize,
        (x, z): (f32, f32),
        scale: f32,
        underfoot: bool,
        holds: &[HeldPoint],
        leaving: &mut Vec<EntityId>,
        wanted: &mut Vec<Wanted>,
    ) {
        for (j, patch) in self.patches.iter_mut().enumerate() {
            let (distance, verdict) = if patch.always() {
                (0.0, want(patch.reach, 0.0, scale, underfoot))
            } else {
                let mut distance = patch.distance(x, z);
                let mut verdict = want(patch.reach, distance, scale, underfoot);
                for hold in holds {
                    let d = patch.distance(hold.x, hold.z);
                    let held = held_want(hold.radius, d);
                    if matches!(held, Want::In { .. })
                        && (d < distance || !matches!(verdict, Want::In { .. }))
                    {
                        distance = d;
                    }
                    verdict = verdict.or(held);
                }
                (distance, verdict)
            };
            match verdict {
                Want::Out if patch.next > 0 => {
                    leaving.append(&mut patch.ids);
                    patch.next = 0;
                }
                Want::In { late } if patch.next < patch.end - patch.first => {
                    wanted.push(Wanted {
                        late,
                        distance,
                        tile,
                        patch: j,
                    });
                }
                _ => {}
            }
        }
    }

    /// Every patch a camera at (`x`, `z`) and draw distance `scale` wants
    /// spawned whole under `terrain` (named `name`): its first frame's
    /// share, before it has one (#2382). How many trees were spawned.
    pub fn spawn_near(
        &mut self,
        (x, z): (f32, f32),
        scale: f32,
        world: &mut FlintWorld,
        terrain: EntityId,
        name: &str,
    ) -> usize {
        let mut leaving = Vec::new();
        let mut wanted = Vec::new();
        self.weigh(0, (x, z), scale, true, &[], &mut leaving, &mut wanted);
        wanted.sort_by(Wanted::order);
        wanted
            .iter()
            .map(|w| self.spawn(w.patch, usize::MAX, world, terrain, name, &mut leaving))
            .sum()
    }

    /// Up to `count` more of patch `j`'s trees spawned under `terrain`
    /// (named `name`). A name already taken by a tree still `leaving` (its
    /// patch went and came back before it was despawned) takes that tree
    /// back. How many were handled.
    pub fn spawn(
        &mut self,
        j: usize,
        count: usize,
        world: &mut FlintWorld,
        terrain: EntityId,
        name: &str,
        leaving: &mut Vec<EntityId>,
    ) -> usize {
        let patch = &mut self.patches[j];
        let from = patch.first + patch.next;
        let end = from.saturating_add(count).min(patch.end);
        let made = crate::scatter::spawn(
            world,
            terrain,
            name,
            &self.spec,
            &self.trees[from..end],
            &ModelAssets::default(),
        );
        patch.ids.extend(made.ids);
        for taken in &made.taken_names {
            let back = world
                .get_id(taken)
                .and_then(|id| leaving.iter().position(|&l| l == id));
            if let Some(k) = back {
                patch.ids.push(leaving.swap_remove(k));
            }
        }
        patch.next += end - from;
        end - from
    }

    /// Of patch `j`'s trees, how many are still to spawn.
    pub fn left(&self, j: usize) -> usize {
        let p = &self.patches[j];
        p.end - p.first - p.next
    }
}

thread_local! {
    /// The forests the bind made of the streamed terrains it held the trees
    /// of (#2382), each with its terrain's entity and name, for the
    /// streamer the scene's subsystem makes next, on the thread that bound
    /// the scene (the host's: the player's, a capture's, a playtest's).
    static HANDED: std::cell::RefCell<Vec<(EntityId, String, Forest)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The bind's share of each streamed terrain's trees it `held` (#2382):
/// a [`Forest`] of every placement, the patches within reach of `focus` at
/// the draw distance `scale` spawned whole (those the streamer's first
/// frame would want, late or in the lead; none of those it would keep or
/// let go), handed to the streamer to spawn the rest by patch as the
/// camera comes. A terrain in at the bind used to spawn every tree it
/// placed, for the streamer to take away again: SkiMountain's mountain
/// spawned 81,000 and thinned them 64 a frame. Whatever an earlier bind
/// on this thread handed and no streamer took goes.
pub(crate) fn hand_over(
    world: &mut FlintWorld,
    held: Vec<crate::scene::HeldTrees>,
    focus: [f32; 3],
    scale: f32,
) {
    let mut forests = Vec::with_capacity(held.len());
    for trees in held {
        let mut forest = Forest::of(&trees.spec, trees.placements, &trees.models, trees.origin);
        forest.spawn_near(
            (focus[0], focus[2]),
            scale,
            world,
            trees.entity,
            &trees.name,
        );
        tracing::info!(
            "Terrain '{}': {} of its {} trees spawned within reach of the camera, the rest to come by patch",
            trees.name,
            forest.spawned(),
            forest.trees.len()
        );
        forests.push((trees.entity, trees.name, forest));
    }
    HANDED.with(|handed| *handed.borrow_mut() = forests);
}

/// The forest [`hand_over`] made of `terrain`'s trees (named `name`) on
/// this thread, taken: `None` when the bind spawned them all (a host that
/// didn't hold them, or with no focus), to be adopted.
pub(super) fn take_handed(terrain: EntityId, name: &str) -> Option<Forest> {
    HANDED.with(|handed| {
        let mut handed = handed.borrow_mut();
        let at = handed
            .iter()
            .position(|(id, n, _)| *id == terrain && n == name)?;
        Some(handed.swap_remove(at).2)
    })
}

/// The rule a placement's name (`<rule>_<column>_<row>`) is of: the one
/// whose name it starts with, followed by two numbers.
fn rule_named(spec: &TerrainSpec, placement: &str) -> Option<usize> {
    spec.scatter.iter().position(|rule| {
        placement
            .strip_prefix(rule.name.as_str())
            .and_then(|rest| rest.strip_prefix('_'))
            .and_then(|rest| rest.split_once('_'))
            .is_some_and(|(c, r)| c.parse::<u32>().is_ok() && r.parse::<u32>().is_ok())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::ScatterRule;

    fn spec() -> TerrainSpec {
        let mut spec = TerrainSpec::default_spec("t");
        let rule = |name: &str, impostor: &str| -> ScatterRule {
            toml::from_str(&format!(
                "name = \"{name}\"\nmodel = \"pine\"\ndensity = 0.01\n{impostor}"
            ))
            .expect("a rule")
        };
        let near = "impostor = { distance = 250.0, fade = 40.0 }";
        spec.scatter = vec![
            rule("pines", near),
            rule("rocks", ""),
            rule("stands", "impostor = { distance = 250.0, mesh = false }"),
            rule("pines_2", near),
        ];
        spec
    }

    fn tree(rule: usize, name: &str, x: f32, z: f32) -> Placement {
        Placement {
            rule,
            name: name.into(),
            model: "pine".into(),
            position: [x, 0.0, z],
            yaw: 0.0,
            scale: 1.0,
        }
    }

    #[test]
    fn a_patch_comes_in_its_lead_is_late_in_its_reach_and_goes_past_its_keep() {
        let r = 290.0;
        assert_eq!(want(r, 100.0, 1.0, false), Want::In { late: true });
        assert_eq!(want(r, 290.0, 1.0, false), Want::In { late: true });
        assert_eq!(want(r, 300.0, 1.0, false), Want::In { late: false });
        assert_eq!(want(r, 354.0, 1.0, false), Want::In { late: false });
        assert_eq!(want(r, 370.0, 1.0, false), Want::Keep);
        assert_eq!(want(r, 387.0, 1.0, false), Want::Out);
        // The draw distance scale moves the meshes' reach, and the patches'
        assert_eq!(want(r, 500.0, 2.0, false), Want::In { late: true });
        assert_eq!(want(r, 200.0, 0.5, false), Want::In { late: false });
        // A rule with no impostor is always in, late only underfoot
        assert_eq!(
            want(f32::INFINITY, 1e9, 1.0, false),
            Want::In { late: false }
        );
        assert_eq!(want(f32::INFINITY, 1e9, 1.0, true), Want::In { late: true });
    }

    #[test]
    fn trees_group_by_square_and_reach_and_cards_alone_are_left_out() {
        let spec = spec();
        let placements = vec![
            tree(0, "pines_0_0", 10.0, 10.0),
            tree(0, "pines_1_0", 70.0, 10.0),
            tree(1, "rocks_0_0", 12.0, 12.0),
            tree(2, "stands_0_0", 11.0, 11.0),
            tree(0, "pines_0_1", 20.0, 30.0),
        ];
        let forest = Forest::of(
            &spec,
            placements,
            &ModelAssets::default(),
            [-64.0, 0.0, 0.0],
        );
        // (-54, 10) and (-44, 30) share a square; (6, 10) is the next; the
        // rock is its own (no reach); the card spawns nothing
        assert_eq!(forest.trees.len(), 4);
        assert_eq!(forest.patches(), 3);
        let shared = forest
            .patches
            .iter()
            .find(|p| p.end - p.first == 2)
            .expect("two pines share a square");
        assert_eq!(shared.min, [-54.0, 10.0]);
        assert_eq!(shared.max, [-44.0, 30.0]);
        assert_eq!(shared.reach, 290.0);
        assert!(forest.patches.iter().any(|p| p.always()));
        assert_eq!(forest.spawned(), 0);
    }

    #[test]
    fn wanted_patches_go_late_first_then_nearest_then_by_tile() {
        let w = |late, distance, tile, patch| Wanted {
            late,
            distance,
            tile,
            patch,
        };
        let mut all = [
            w(false, 10.0, 0, 0),
            w(true, 200.0, 1, 3),
            w(false, 10.0, 0, 1),
            w(true, 50.0, 2, 0),
            w(false, 5.0, 1, 0),
        ];
        all.sort_by(Wanted::order);
        let order: Vec<(usize, usize)> = all.iter().map(|w| (w.tile, w.patch)).collect();
        assert_eq!(order, vec![(2, 0), (1, 3), (1, 0), (0, 0), (0, 1)]);
    }

    /// #2279: a streamed tile's children are its trees and its rock, and
    /// neither is taken for the other: its forest adopts the trees alone
    /// (a scatter rule called `rocks` among them), and its rock's pieces
    /// are the pieces alone (not the rule's mesh, which stays drawn).
    #[test]
    fn no_tree_is_taken_for_rock_and_no_rock_for_a_tree() {
        let mut spec = spec();
        spec.rock = vec![
            toml::from_str("name = \"wall\"\npoints = [[0.1, 0.5], [0.9, 0.5]]")
                .expect("a rock rule"),
        ];
        let mut world = flint_ecs::FlintWorld::new();
        let terrain = world.spawn("t").unwrap();
        let mut child = |name: &str, model: bool| {
            let id = world.spawn(format!("t__{name}")).unwrap();
            world.set_parent(id, terrain).unwrap();
            world
                .set_component(
                    id,
                    comp::TRANSFORM,
                    toml::from_str("position = [1.0, 0.0, 2.0]").unwrap(),
                )
                .unwrap();
            if model {
                world
                    .set_component(id, comp::MODEL, toml::from_str("asset = \"pine\"").unwrap())
                    .unwrap();
            }
            id
        };
        let pine = child("pines_0_0", true);
        let rocks_tree = child("rocks_3_4", true);
        let piece = child("rock_wall_0", false);
        let other_piece = child("rock_wall_12", false);
        let mesh = child("rocks_wall", true);
        let children = crate::scatter::scattered_children(&world, terrain, "t");
        assert_eq!(children.len(), 5);
        let forest = Forest::adopt(&world, "t", Some(&spec), [0.0; 3], &children);
        let mut trees: Vec<&str> = forest.trees.iter().map(|t| t.name.as_str()).collect();
        trees.sort();
        assert_eq!(trees, ["pines_0_0", "rocks_3_4"]);
        let rock = crate::player::stream::rock_pieces(&world, "t", Some(&spec), &children);
        assert_eq!(rock, [piece, other_piece]);
        for id in [pine, rocks_tree, mesh] {
            assert!(!rock.contains(&id));
        }
        // With no recipe there is no rock, and nothing is taken for it
        assert!(crate::player::stream::rock_pieces(&world, "t", None, &children).is_empty());
    }

    #[test]
    fn a_placements_rule_is_the_one_its_name_starts_with_and_two_numbers() {
        let spec = spec();
        assert_eq!(rule_named(&spec, "pines_12_40"), Some(0));
        assert_eq!(rule_named(&spec, "pines_2_12_40"), Some(3));
        assert_eq!(rule_named(&spec, "rocks_0_0"), Some(1));
        assert_eq!(rule_named(&spec, "pines_x_1"), None);
        assert_eq!(rule_named(&spec, "ferns_1_1"), None);
    }

    #[test]
    fn patches_spawn_near_the_camera_go_past_their_keep_and_come_back_whole() {
        let spec = spec();
        let mut world = FlintWorld::new();
        let terrain = world.spawn("t").unwrap();
        // A row of pines every 10 m along x, out to 1 km
        let placements: Vec<Placement> = (0..100)
            .map(|i| tree(0, &format!("pines_{i}_0"), i as f32 * 10.0, 5.0))
            .collect();
        let mut forest = Forest::of(&spec, placements, &ModelAssets::default(), [0.0; 3]);
        let mut leaving = Vec::new();
        let mut frame = |forest: &mut Forest, x: f32, leaving: &mut Vec<EntityId>| {
            let mut wanted = Vec::new();
            forest.weigh(0, (x, 5.0), 1.0, false, &[], leaving, &mut wanted);
            wanted.sort_by(Wanted::order);
            for w in wanted {
                forest.spawn(w.patch, usize::MAX, &mut world, terrain, "t", leaving);
            }
        };
        // At x = 0 the patches within 290 + 64 m: x up to 383 (the square
        // from 320 to 383 is 320 m off its nearest tree)
        frame(&mut forest, 0.0, &mut leaving);
        assert_eq!(forest.spawned(), 39);
        assert!(leaving.is_empty());
        let ids = |forest: &Forest| {
            let mut ids: Vec<EntityId> =
                forest.patches.iter().flat_map(|p| p.ids.clone()).collect();
            ids.sort();
            ids
        };
        let first = ids(&forest);
        // Far down the row the first patches go (x 0 to 383 is past 290 +
        // 96 of 800), and the far end's come: x 450 to 990
        frame(&mut forest, 800.0, &mut leaving);
        assert!(first.iter().all(|id| leaving.contains(id)));
        assert_eq!(forest.spawned(), 55);
        // And back before they are despawned: the same entities return,
        // and the far end's go
        frame(&mut forest, 0.0, &mut leaving);
        assert_eq!(ids(&forest), first);
        assert_eq!(leaving.len(), 55);
        assert!(first.iter().all(|id| !leaving.contains(id)));
    }

    /// #2382: a streamed terrain in at the bind spawns the patches a camera
    /// there wants (in reach and in the lead), none it would only keep or
    /// let go, and hands the rest to the streamer, whose first frame there
    /// then wants nothing more and lets nothing go.
    #[test]
    fn the_binds_share_is_what_the_first_frame_wants_and_the_rest_is_handed_over() {
        let mut world = FlintWorld::new();
        let terrain = world.spawn("t").unwrap();
        // A row of pines every 10 m along x, out to 1 km
        let placements: Vec<Placement> = (0..100)
            .map(|i| tree(0, &format!("pines_{i}_0"), i as f32 * 10.0, 5.0))
            .collect();
        let held = crate::scene::HeldTrees {
            entity: terrain,
            name: "t".into(),
            spec: spec(),
            placements,
            models: ModelAssets::default(),
            origin: [0.0; 3],
        };
        hand_over(&mut world, vec![held], [0.0, 30.0, 5.0], 1.0);
        let mut forest = take_handed(terrain, "t").expect("handed over");
        assert!(take_handed(terrain, "t").is_none(), "taken once");
        // What a frame at x = 0 spawns (x up to 383), and no more entities
        assert_eq!(forest.spawned(), 39);
        assert_eq!(forest.trees.len(), 100);
        assert_eq!(world.children(terrain).len(), 39);
        let (mut leaving, mut wanted) = (Vec::new(), Vec::new());
        forest.weigh(0, (0.0, 5.0), 1.0, false, &[], &mut leaving, &mut wanted);
        assert!(wanted.is_empty(), "{wanted:?}");
        assert!(leaving.is_empty());
        // Down the row, the far end's patches are the streamer's to spawn
        forest.weigh(0, (800.0, 5.0), 1.0, false, &[], &mut leaving, &mut wanted);
        assert_eq!(leaving.len(), 39);
        assert!(!wanted.is_empty());
        // A draw distance scale past 1 reaches farther from the bind too
        let mut world = FlintWorld::new();
        let terrain = world.spawn("t").unwrap();
        let held = crate::scene::HeldTrees {
            entity: terrain,
            name: "t".into(),
            spec: spec(),
            placements: (0..100)
                .map(|i| tree(0, &format!("pines_{i}_0"), i as f32 * 10.0, 5.0))
                .collect(),
            models: ModelAssets::default(),
            origin: [0.0; 3],
        };
        hand_over(&mut world, vec![held], [0.0, 30.0, 5.0], 2.0);
        assert!(take_handed(terrain, "t").unwrap().spawned() > 39);
    }

    #[test]
    fn a_held_patch_is_late_within_its_radius_and_wanted_or_kept_past_it() {
        assert_eq!(held_want(20.0, 0.0), Want::In { late: true });
        assert_eq!(held_want(20.0, 20.0), Want::In { late: true });
        assert_eq!(held_want(20.0, 84.0), Want::In { late: false });
        assert_eq!(held_want(20.0, 100.0), Want::Keep);
        assert_eq!(held_want(20.0, 117.0), Want::Out);
        // Radius 0: the patches round the point still come, its own late
        assert_eq!(held_want(0.0, 0.0), Want::In { late: true });
        assert_eq!(held_want(0.0, 50.0), Want::In { late: false });
        // Either one that wants a patch has it
        let late = Want::In { late: true };
        let lead = Want::In { late: false };
        assert_eq!(Want::Out.or(lead), lead);
        assert_eq!(lead.or(late), late);
        assert_eq!(Want::Keep.or(Want::Out), Want::Keep);
        assert_eq!(Want::Keep.or(lead), lead);
        assert_eq!(Want::Out.or(Want::Out), Want::Out);
    }

    /// #2268: a point held a kilometre from the camera has the trunks of
    /// the patches round it, late and nearest it, and they go when the
    /// hold does; a hold with no tree near it spawns none.
    #[test]
    fn a_held_point_far_from_the_camera_spawns_the_patches_round_it() {
        let spec = spec();
        let mut world = FlintWorld::new();
        let terrain = world.spawn("t").unwrap();
        // A row of pines every 10 m along x, out to 1 km
        let placements: Vec<Placement> = (0..100)
            .map(|i| tree(0, &format!("pines_{i}_0"), i as f32 * 10.0, 5.0))
            .collect();
        let mut forest = Forest::of(&spec, placements, &ModelAssets::default(), [0.0; 3]);
        let mut leaving = Vec::new();
        // The camera 2 km down the row: nothing is within its reach
        let camera = (-2000.0, 5.0);
        let mut frame = |forest: &mut Forest, holds: &[HeldPoint], leaving: &mut Vec<_>| {
            let mut wanted = Vec::new();
            forest.weigh(0, camera, 1.0, false, holds, leaving, &mut wanted);
            wanted.sort_by(Wanted::order);
            for w in &wanted {
                forest.spawn(w.patch, usize::MAX, &mut world, terrain, "t", leaving);
            }
            wanted
        };
        assert!(frame(&mut forest, &[], &mut leaving).is_empty());
        assert_eq!(forest.spawned(), 0);

        // A hold with no forest round it spawns nothing
        let bare = HeldPoint {
            x: 500.0,
            z: 400.0,
            radius: 20.0,
        };
        assert!(frame(&mut forest, &[bare], &mut leaving).is_empty());
        assert_eq!(forest.spawned(), 0);

        // Held at x 700 with radius 20: the squares from 640 to 767 hold a
        // tree within it (at 700 and 710), late, nearest first; those whose
        // nearest tree is within 64 m more (576 to 639, 768 to 831) come
        // under the budget
        let held = HeldPoint {
            x: 700.0,
            z: 5.0,
            radius: 20.0,
        };
        let wanted = frame(&mut forest, &[held], &mut leaving);
        let late: Vec<f32> = wanted
            .iter()
            .filter(|w| w.late)
            .map(|w| w.distance)
            .collect();
        assert_eq!(late, [0.0, 10.0]);
        assert_eq!(wanted.len(), 4);
        assert!(wanted.iter().all(|w| w.distance <= 84.0));
        // x 580 to 830: 26 trunks
        assert_eq!(forest.spawned(), 26);
        let spawned: Vec<f32> = forest
            .patches
            .iter()
            .filter(|p| !p.ids.is_empty())
            .flat_map(|p| [p.min[0], p.max[0]])
            .collect();
        assert_eq!(spawned.iter().copied().fold(f32::INFINITY, f32::min), 580.0);
        assert_eq!(spawned.iter().copied().fold(0.0, f32::max), 830.0);

        // Let go, they go
        frame(&mut forest, &[bare], &mut leaving);
        assert_eq!(forest.spawned(), 0);
        assert_eq!(leaving.len(), 26);
    }
}
