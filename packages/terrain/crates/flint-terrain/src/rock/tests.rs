use super::*;

/// A rule from its TOML body, named `name`.
fn rule(name: &str, body: &str) -> RockRule {
    toml::from_str(&format!("name = \"{name}\"\n{body}")).expect("a rock rule")
}

/// 200 m square of ground, flat at 10 m, sampled each metre.
fn flat() -> impl Fn(f32, f32) -> f32 {
    |_x, _z| 10.0
}

fn ground(height: &dyn Fn(f32, f32) -> f32) -> Ground<'_> {
    Ground {
        width: 200.0,
        depth: 200.0,
        cell: 1.0,
        height,
    }
}

/// Whether `p` is inside the piece's solid, `margin` metres in from every
/// face (a negative margin: within that much outside).
fn inside(piece: &Piece, p: V3, margin: f32) -> bool {
    piece.faces.iter().all(|face| {
        let n = newell(face);
        dot(n, sub(p, face[0])) <= -margin
    })
}

/// The point `d` metres left of the line from `a` to `b` at share `t`.
fn beside(a: [f32; 2], b: [f32; 2], t: f32, d: f32, y: f32) -> V3 {
    let along = norm2d([b[0] - a[0], b[1] - a[1]]);
    let left = [along[1], -along[0]];
    [
        a[0] + (b[0] - a[0]) * t + left[0] * d,
        y,
        a[1] + (b[1] - a[1]) * t + left[1] * d,
    ]
}

#[test]
fn every_piece_is_a_closed_solid_wound_outward() {
    let height = flat();
    let rules = [
        rule(
            "slot",
            "points = [[0.2, 0.5], [0.5, 0.45], [0.8, 0.6]]\nside = \"both\"\noffset = 3.5",
        ),
        rule(
            "fins",
            "points = [[0.2, 0.2], [0.6, 0.2]]\nside = \"fin\"\noffset = 1.2",
        ),
        rule(
            "lip",
            "points = [[0.2, 0.8], [0.8, 0.8]]\nfrom = \"line\"\nheight = 0\nbank = 0",
        ),
    ];
    let rocks = place(&rules, &ground(&height), 7);
    assert!(rocks.issues.is_empty(), "{:?}", rocks.issues);
    assert!(rocks.pieces.len() > 60, "{} pieces", rocks.pieces.len());
    for piece in &rocks.pieces {
        assert!(piece.faces.len() >= 6, "{} faces", piece.faces.len());
        let centre = piece.centre();
        // Its volume by the divergence theorem: positive only if every face
        // is wound counter-clockwise seen from outside
        let mut volume = 0.0;
        for face in &piece.faces {
            assert!(
                dot(newell(face), sub(face[0], centre)) > 0.0,
                "a face of {}/{} looks inward",
                piece.rule,
                piece.index
            );
            for i in 1..face.len() - 1 {
                volume += dot(face[0], cross(face[i], face[i + 1])) / 6.0;
            }
        }
        assert!(
            volume > 1.0,
            "{}/{}: volume {volume}",
            piece.rule,
            piece.index
        );
        // Every corner on or inside every face's plane: convex
        for p in piece.points() {
            assert!(inside(piece, p, -1e-3), "{p:?} lies outside its own solid");
        }
    }
}

#[test]
fn a_slot_written_three_and_a_half_out_measures_seven_metres() {
    let height = flat();
    let line = [[0.2f32 * 200.0, 0.5 * 200.0], [0.8 * 200.0, 0.5 * 200.0]];
    let rules = [rule(
        "slot",
        "points = [[0.2, 0.5], [0.8, 0.5]]\nside = \"both\"\noffset = 3.5",
    )];
    let rocks = place(&rules, &ground(&height), 3);
    // Across the slot at a skier's height, all along it but its ends: the
    // last point outside the left wall and the first inside the right one
    for k in 1..40 {
        let t = 0.05 + 0.9 * k as f32 / 40.0;
        for y in [10.2, 11.0, 11.8] {
            let wall_at = |sign: f32| -> f32 {
                let mut d = 0.0f32;
                while d < 10.0 {
                    let p = beside(line[0], line[1], t, sign * d, y);
                    if rocks.pieces.iter().any(|piece| inside(piece, p, 0.0)) {
                        return d;
                    }
                    d += 0.001;
                }
                f32::INFINITY
            };
            let width = wall_at(1.0) + wall_at(-1.0);
            assert!(
                (width - 7.0).abs() < 0.003,
                "at {t:.2} along, {y} m up: {width} m between the walls"
            );
        }
    }
}

#[test]
fn a_slot_round_a_bend_is_never_narrower_than_written() {
    let height = flat();
    let rules = [rule(
        "slot",
        "points = [[0.2, 0.5], [0.4, 0.5], [0.55, 0.62], [0.7, 0.62], [0.8, 0.45]]\n\
         side = \"both\"\noffset = 3.5\npiece = 4",
    )];
    let rocks = place(&rules, &ground(&height), 11);
    let line: Vec<[f32; 2]> = rules[0]
        .points
        .iter()
        .map(|p| [p[0] as f32 * 200.0, p[1] as f32 * 200.0])
        .collect();
    let mut nearest = f32::INFINITY;
    let mut roofs = 0;
    for piece in &rocks.pieces {
        for p in piece.points() {
            let d = line
                .windows(2)
                .map(|w| point_segment([p[0], p[2]], w[0], w[1]))
                .fold(f32::INFINITY, f32::min);
            if piece.roof {
                // A roof may jut into the slot, but only over a skier's
                // head: the ground's 10 m, `straight`'s 2 and the clearance
                assert!(
                    d >= 3.5 - 0.25 * 3.5 - 1e-3,
                    "a roof juts {d} m from the line"
                );
                assert!(
                    p[1] >= 10.0 + 2.0 + ROOF_CLEAR - 1e-3,
                    "a roof hangs at {} m",
                    p[1]
                );
            } else {
                nearest = nearest.min(d);
            }
        }
        roofs += usize::from(piece.roof);
    }
    assert!(
        (nearest - 3.5).abs() < 1e-3,
        "the nearest wall is {nearest} m from the line"
    );
    assert!(roofs > 0, "no roof over the slot");
}

#[test]
fn a_walls_pieces_vary_in_length_and_its_roofs_run_together() {
    let height = flat();
    let rules = [rule(
        "wall",
        "points = [[0.1, 0.5], [0.9, 0.5]]\nheight = 14\ndepth = 8\nstraight = 2.5\noverhang = 1",
    )];
    let rocks = place(&rules, &ground(&height), 4);
    let walls: Vec<&Piece> = rocks.pieces.iter().filter(|p| !p.roof).collect();
    let lengths: Vec<f32> = walls.iter().map(|p| p.half).collect();
    let (short, long) = lengths
        .iter()
        .fold((f32::INFINITY, 0.0f32), |(s, l), &h| (s.min(h), l.max(h)));
    assert!(long - short > 0.5, "pieces from {short} to {long} m half");
    // Every piece inside the line's ends has its roof at `overhang = 1`, at
    // one height along a run, never under the band and its clearance
    let roofs: Vec<&Piece> = rocks.pieces.iter().filter(|p| p.roof).collect();
    assert_eq!(roofs.len(), walls.len() - 2, "a roof a piece but the ends");
    for roof in &roofs {
        let low = roof
            .points()
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min);
        assert!(
            low >= 10.0 + 2.5 + ROOF_CLEAR - 1e-3,
            "a roof's underside at {low}"
        );
        assert!(inside_any(&walls, roof.centre()) || roof.faces.len() >= 6);
    }
    // A roof juts past the face (the line, z = 100; the rock is at z < 100)
    // over the band, and no wall does
    assert!(roofs
        .iter()
        .all(|r| r.points().iter().any(|p| p[2] > 100.0 + 0.3)));
    assert!(walls
        .iter()
        .all(|w| w.points().iter().all(|p| p[2] <= 100.0 + 1e-3)));
}

fn inside_any(pieces: &[&Piece], p: V3) -> bool {
    pieces.iter().any(|piece| inside(piece, p, 0.0))
}

#[test]
fn snow_lies_on_what_looks_up_and_the_rock_is_textured_by_its_beds() {
    let height = flat();
    let rules = [rule(
        "wall",
        "points = [[0.2, 0.5], [0.8, 0.5]]\nheight = 12\nsnow = 1",
    )];
    let rocks = place(&rules, &ground(&height), 9);
    let (mut rock, mut snow) = (MeshPart::default(), MeshPart::default());
    for piece in rocks.of_rule(0) {
        piece.mesh(&rules[0], &mut rock, &mut snow);
    }
    assert!(rock.triangles() > 0 && snow.triangles() > 0);
    assert_eq!(rock.positions.len() % 3, 0);
    // Snow only on faces that look up, opaque, some of it deep (whitest)
    assert!(snow.normals.iter().all(|n| n[1] > 0.4));
    assert!(snow.colors.iter().all(|c| c[3] == 1.0));
    assert!(snow.colors.iter().any(|c| c[2] > 0.99));
    // Less of it than of the faces it lies on: it lies in patches
    let area = |part: &MeshPart, up: bool| -> f32 {
        (0..part.triangles())
            .filter(|&t| !up || part.normals[3 * t][1] > 0.4)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| part.positions[3 * t + k]);
                0.5 * dot(cross(sub(b, a), sub(c, a)), cross(sub(b, a), sub(c, a))).sqrt()
            })
            .sum()
    };
    let (lying, under) = (area(&snow, false), area(&rock, true));
    assert!(
        lying > 0.1 * under && lying < 0.98 * under,
        "{lying} m² of snow on {under}"
    );
    // A face that stands is unrolled with v down its height, so a bed is
    // one height: two corners at one height on one face share their v
    for tri in 0..rock.triangles() {
        let n = rock.normals[3 * tri];
        if n[1].abs() > 0.75 {
            continue;
        }
        for (a, b) in [(0, 1), (1, 2), (0, 2)] {
            let (pa, pb) = (rock.positions[3 * tri + a], rock.positions[3 * tri + b]);
            if (pa[1] - pb[1]).abs() < 1e-4 {
                let (va, vb) = (rock.uvs[3 * tri + a][1], rock.uvs[3 * tri + b][1]);
                assert!((va - vb).abs() < 1e-3, "v {va} against {vb} at one height");
            }
        }
    }
}

#[test]
fn a_straight_walls_face_is_one_plane_up_to_a_skiers_height() {
    // What a body sliding along the foot of a wall meets: just off the
    // face, no rock; just in, rock, from piece to piece, every 5 cm along
    let height = flat();
    let rules = [rule(
        "wall",
        "points = [[0.2, 0.5], [0.8, 0.5]]\noffset = 2\nstraight = 2",
    )];
    let rocks = place(&rules, &ground(&height), 5);
    let line = [[40.0f32, 100.0], [160.0, 100.0]];
    let mut s = 0.0;
    while s < 1.0 {
        // The line's own ends are chamfered: from a piece in to a piece in
        let t = 0.05 + 0.9 * s;
        for y in [9.0, 10.0, 11.0, 11.95] {
            let off = beside(line[0], line[1], t, 1.99, y);
            let on = beside(line[0], line[1], t, 2.01, y);
            assert!(
                !rocks.pieces.iter().any(|p| inside(p, off, 0.0)),
                "rock stands out of the face at {t:.3}, {y} m"
            );
            assert!(
                rocks.pieces.iter().any(|p| inside(p, on, 0.0)),
                "a notch in the face at {t:.3}, {y} m"
            );
        }
        s += 0.05 / 120.0;
    }
}

#[test]
fn the_ground_sinks_under_a_piece_and_banks_against_its_face() {
    // A hillside rising behind the wall: lowered under the rock, never
    // through its face; snow against its foot
    let height = |_x: f32, z: f32| 10.0 + 0.5 * (100.0 - z).max(0.0);
    let rules = [rule(
        "wall",
        "points = [[0.2, 0.5], [0.8, 0.5]]\noffset = 0\nbank = 0.4\nbank_width = 2",
    )];
    // The line runs +X, so its left (the wall's side) is -Z
    let rocks = place(&rules, &ground(&height), 9);
    for piece in &rocks.pieces {
        for x in [70.0f32, 100.0, 130.0] {
            let z = 99.0;
            let (a, o) = piece.local(x, z);
            if !piece.over(a, o) {
                continue;
            }
            // The bank carried on into the rock: level with the snow in
            // front, never the hillside behind
            let carved = rocks.carve(x, z, height(x, z));
            assert!(carved <= 10.4 + 1e-4, "{carved} at the face's foot");
        }
    }
    for x in [70.0f32, 100.0, 130.0] {
        // Behind the face the hill is lowered to the rock's top or the floor
        let z = 97.0;
        let carved = rocks.carve(x, z, height(x, z));
        let top = rocks
            .pieces
            .iter()
            .filter(|p| {
                let (a, o) = p.local(x, z);
                p.over(a, o)
            })
            .map(|p| {
                let (a, o) = p.local(x, z);
                p.top_at(a, o)
            })
            .fold(f32::INFINITY, f32::min);
        assert!(carved < top, "{carved} pokes through a top at {top}");
        // In front: the bank, highest at the face, gone past its width
        let at = |z: f32| rocks.carve(x, z, height(x, z)) - height(x, z);
        assert!(
            (at(100.01) - 0.4).abs() < 0.01,
            "{} at the face",
            at(100.01)
        );
        assert!(at(101.0) > 0.05 && at(101.0) < at(100.01));
        assert_eq!(at(102.5), 0.0);
        // Far off, untouched
        assert_eq!(rocks.carve(x, 150.0, 3.0), 3.0);
    }
}

#[test]
fn a_lip_is_flush_with_the_shelf_on_its_line() {
    // A shelf at 20 m to z = 100, a drop to 5 m past it: the lip's top is
    // the shelf's height, its face the drop's
    let height = |_x: f32, z: f32| if z <= 100.0 { 20.0 } else { 5.0 };
    let rules = [rule(
        "lip",
        "points = [[0.8, 0.5], [0.2, 0.5]]\nfrom = \"line\"\nheight = 0\nbank = 0\ndepth = 6",
    )];
    // Going -X, the left is +Z: the drop's side
    let rocks = place(&rules, &ground(&height), 4);
    for piece in &rocks.pieces {
        let (a, o) = piece.local(100.0, 101.0);
        if piece.over(a, o) {
            let top = piece.top_at(a, o);
            assert!((top - 20.0).abs() < 0.1, "the lip's top is at {top}");
        }
        let lowest = piece.points().iter().map(|p| p[1]).fold(f32::MAX, f32::min);
        assert!(
            lowest < 5.0,
            "the lip stands at {lowest}, over the drop's foot"
        );
    }
}

#[test]
fn rock_is_placed_the_same_every_time_and_by_its_own_name() {
    let height = flat();
    let a = rule(
        "a",
        "points = [[0.2, 0.5], [0.8, 0.5]]\nside = \"both\"\noffset = 3",
    );
    let b = rule(
        "b",
        "points = [[0.2, 0.2], [0.8, 0.2]]\nside = \"fin\"\noffset = 1",
    );
    let once = place(&[a.clone(), b.clone()], &ground(&height), 1);
    let again = place(&[a.clone(), b.clone()], &ground(&height), 1);
    let alone = place(&[b], &ground(&height), 1);
    let faces = |rocks: &Rocks, rule: usize| -> Vec<Vec<V3>> {
        rocks.of_rule(rule).flat_map(|p| p.faces.clone()).collect()
    };
    assert_eq!(faces(&once, 0), faces(&again, 0));
    assert_eq!(
        faces(&once, 1),
        faces(&alone, 0),
        "another rule moved b's rock"
    );
    let reseeded = place(&[a], &ground(&height), 2);
    assert_ne!(faces(&once, 0), faces(&reseeded, 0));
}

#[test]
fn a_rule_with_too_few_points_places_nothing_and_says_why() {
    let height = flat();
    let rocks = place(&[rule("one", "points = [[0.5, 0.5]]")], &ground(&height), 1);
    assert!(rocks.is_empty());
    assert_eq!(rocks.issues.len(), 1, "{:?}", rocks.issues);
    assert!(rocks.issues[0].contains("a line needs two"));
}

#[test]
fn a_grid_carves_a_sample_as_the_point_it_stands_on() {
    let grid = Grid {
        samples: 201,
        width: 200.0,
        depth: 200.0,
        scale: 20.0,
    };
    let rules = [rule(
        "wall",
        "points = [[0.2, 0.5], [0.8, 0.5]]\noffset = 0",
    )];
    let rocks = grid.place(&rules, 1, &|_| 0.5);
    for i in [0usize, 100 * 201 + 100, 99 * 201 + 100, 101 * 201 + 100] {
        let (x, z) = grid.at(i);
        let (a, b) = (grid.carve(&rocks, i, 0.5) * 20.0, rocks.carve(x, z, 10.0));
        assert!((a - b).abs() < 1e-5, "{a} against {b}");
    }
}

/// The Cliffs' recipe (`packages/terrain/examples/cliffs/`) made whole,
/// and again as a 2 x 2 range whose tiles stream (#2279), in a world of
/// its own in a fresh folder: the tiled recipe is the Cliffs' with
/// `tiles = 2`. Returns the folder, the whole terrain's made, and each
/// tile's.
fn cliffs_whole_and_streamed() -> (
    std::path::PathBuf,
    crate::source::MadeTerrain,
    Vec<crate::source::MadeTerrain>,
) {
    cliffs_whole_and_streamed_with("")
}

/// [`cliffs_whole_and_streamed`] with `more` (TOML tables) added to the
/// end of both recipes.
fn cliffs_whole_and_streamed_with(
    more: &str,
) -> (
    std::path::PathBuf,
    crate::source::MadeTerrain,
    Vec<crate::source::MadeTerrain>,
) {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let call = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "flint-terrain-cliffs-{}-{call}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let recipe = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../terrain/examples/cliffs/cliffs.terrain.toml");
    // As LF whatever the checkout wrote
    let text = flint_core::vfs::read_to_string(recipe)
        .unwrap()
        .replace("\r\n", "\n")
        + more;
    std::fs::write(dir.join("cliffs.terrain.toml"), &text).unwrap();
    let tiled = text.replacen(
        "chunk_resolution = 64\n",
        "chunk_resolution = 64\ntiles = 2\n",
        1,
    );
    assert!(tiled != text, "the recipe's [geometry] moved");
    std::fs::write(dir.join("tiles.terrain.toml"), tiled).unwrap();
    let project = flint_core::project::Project::for_scene(&dir.join("cliffs.scene.toml"));
    let mut world = flint_ecs::FlintWorld::new();
    let make = |world: &mut flint_ecs::FlintWorld, name: &str, terrain: &str| {
        let id = world.spawn(name).unwrap();
        world
            .set_component(
                id,
                crate::components::TERRAIN,
                toml::from_str(terrain).unwrap(),
            )
            .unwrap();
        let view = world.view(id, crate::components::TERRAIN);
        crate::source::make_terrain(&view, &project, &dir).unwrap()
    };
    let whole = make(&mut world, "whole", "spec = \"cliffs.terrain.toml\"");
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]]
        .iter()
        .map(|[c, r]| {
            let terrain =
                format!("spec = \"tiles.terrain.toml\"\ntile = [{c}, {r}]\nload_radius = 100.0");
            make(&mut world, &format!("cliffs_{c}_{r}"), &terrain)
        })
        .collect();
    (dir, whole, tiles)
}

/// Every piece a terrain spawns, by its name less the terrain's: its
/// centre and its hull's points, as the world holds them.
fn spawned_pieces(
    made: &crate::source::MadeTerrain,
    name: &str,
    pieces: bool,
) -> (Vec<(String, toml::Value, toml::Value)>, Spawned) {
    let mut world = flint_ecs::FlintWorld::new();
    let terrain = world.spawn(name).unwrap();
    let spec = &made.recipe.as_ref().unwrap().source.spec;
    let rocks = made.rocks.as_ref().expect("rock placed");
    let (spawned, piece_ids) = spawn_parts(
        &mut world,
        terrain,
        name,
        &spec.rock,
        rocks,
        &|c| on_its_tile(made, c),
        pieces,
    );
    let prefix = format!("{name}__");
    let pieces = piece_ids
        .iter()
        .map(|&id| {
            (
                world
                    .get_name(id)
                    .unwrap()
                    .strip_prefix(&prefix)
                    .unwrap()
                    .to_string(),
                world.get_component(id, "transform").unwrap().clone(),
                world.get_component(id, "collider").unwrap().clone(),
            )
        })
        .collect();
    (pieces, spawned)
}

/// #2279's first box: the Cliffs on a 2 x 2 range whose tiles stream place
/// the same pieces, at the same places, as the recipe drawn whole. Each
/// tile spawns its share (the slot down x = 0 straddles the border between
/// two tiles, a wall on each), and together they are the whole's pieces,
/// name, centre and hull to the bit, each on one tile; and the heights
/// each tile carves are the whole's at the same samples.
#[test]
fn the_cliffs_on_a_streamed_range_are_the_cliffs_drawn_whole() {
    let (dir, whole, tiles) = cliffs_whole_and_streamed();
    let _ = std::fs::remove_dir_all(&dir);
    let (mut want, all) = spawned_pieces(&whole, "t", true);
    assert_eq!(all.pieces, 99, "the Cliffs' 99 pieces (its README)");
    let mut got = Vec::new();
    for (i, tile) in tiles.iter().enumerate() {
        let (pieces, spawned) = spawned_pieces(tile, "t", true);
        assert!(spawned.pieces > 0, "tile {i} stands no rock");
        got.extend(pieces);
    }
    want.sort_by(|a, b| a.0.cmp(&b.0));
    got.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(got.len(), want.len(), "a piece on two tiles, or on none");
    assert!(got == want, "the tiles' pieces aren't the whole's");
    // The slot's walls are on both sides of x = 0, the border: some on the
    // west tiles, some on the east
    let slot_tiles: std::collections::BTreeSet<usize> = tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            spawned_pieces(t, "t", true)
                .0
                .iter()
                .any(|(n, ..)| n.starts_with("rock_slot_"))
        })
        .map(|(i, _)| i)
        .collect();
    assert_eq!(slot_tiles, [0, 1].into(), "the slot's two walls by tile");
    // Each tile's heights are the whole's carved heights at its samples
    let n = whole.heightmap.width as usize;
    let side = tiles[0].heightmap.width as usize;
    for (i, tile) in tiles.iter().enumerate() {
        let (c, r) = (i % 2, i / 2);
        let heights = tile.heightmap.heights();
        let whole_heights = whole.heightmap.heights();
        for row in 0..side {
            for col in 0..side {
                let at = (r * (side - 1) + row) * n + c * (side - 1) + col;
                assert_eq!(
                    heights[row * side + col].to_bits(),
                    whole_heights[at].to_bits(),
                    "tile {i}'s sample ({col}, {row})"
                );
            }
        }
    }
}

/// Epic #1984's "together" on a range that streams: a 2 x 2 Cliffs (#2279)
/// with the close-out's forest rule added plants, tile by tile, the trees the Cliffs drawn whole plant beside
/// their rock (#2280), each on one tile, at the same place and the same
/// height, to the bit (#2304: a tile reads its range's heights carved, as
/// the whole draws them); so no tile's tree stands in a piece or in the
/// slot's way, though each tile places over its range's rock (#2279), and
/// none is sunk into a bank. At the default `rock_clearance` and at 0,
/// where a trunk stands against a face, in the bank's 0.4 m.
#[test]
fn a_streamed_ranges_forest_keeps_off_its_rock_as_the_whole_ones_does() {
    for clearance in ["", "rock_clearance = 0.0\n"] {
        streamed_forest_stands_as_the_whole_ones(clearance);
    }
}

/// The close-out's forest, its rule ending `more`, on the streamed Cliffs
/// and the whole: the same trees, to the bit, none on the rock's ground.
fn streamed_forest_stands_as_the_whole_ones(more: &str) {
    let forest = format!(
        "\n[[scatter]]\nname = \"forest\"\nmodel = \"pine\"\ndensity = 0.02\n\
         spacing = 4.0\nslope_max = 1.2\nscale = [0.8, 1.2]\n\
         collider = {{ radius = 0.25, height = 6.0 }}\n{more}"
    );
    let (dir, whole, tiles) = cliffs_whole_and_streamed_with(&forest);
    let _ = std::fs::remove_dir_all(&dir);
    let at = |p: &crate::scatter::Placement| (p.name.clone(), p.position.map(f32::to_bits));
    let mut want: Vec<_> = crate::scatter::placed(&whole, None)
        .unwrap()
        .placements
        .iter()
        .map(at)
        .collect();
    let mut got = Vec::new();
    for (i, tile) in tiles.iter().enumerate() {
        let share = crate::scatter::placed(tile, None).unwrap().placements;
        assert!(!share.is_empty(), "tile {i} plants no tree");
        got.extend(share.iter().map(at));
    }
    want.sort_by(|a, b| a.0.cmp(&b.0));
    got.sort_by(|a, b| a.0.cmp(&b.0));
    // The whole's forest beside the rock is #2280's 1,081 pines (1,097 at
    // no clearance)
    assert!(want.len() > 1000, "{}", want.len());
    assert_eq!(got.len(), want.len(), "a tree on two tiles, or on none");
    let mut most_dy = 0.0f32;
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g.0, w.0);
        let y = |p: &[u32; 3]| f32::from_bits(p[1]);
        most_dy = most_dy.max((y(&g.1) - y(&w.1)).abs());
    }
    eprintln!(
        "streamed cliffs forest ({more:?}): {} trees, most dy {most_dy}",
        got.len()
    );
    // Where it stands, and how high: a tile's tree on its range's carved
    // heights, as the whole's on its carved heightmap (#2304; before, a
    // tile read the heights before the carve, 0.30 m low in a bank)
    for (g, w) in got.iter().zip(&want) {
        assert_eq!(g.1, w.1, "{} stands elsewhere on its tile", g.0);
    }
    // ...and none of them is in the rock: each tile's rock is the whole's,
    // so the range's keep is the whole's keep
    let rocks = tiles[0].rocks.as_ref().unwrap();
    let kept = got
        .iter()
        .filter(|(_, p)| rocks.keeps(f32::from_bits(p[0]), f32::from_bits(p[2]), 0.0))
        .count();
    assert_eq!(kept, 0, "trees on the rock's own ground");
}

/// A tile left out at the bind (#2279) draws its rock from the load: its
/// meshes alone, which are its share of the whole's triangles, with no
/// piece to collide; and coming in, its pieces join the mesh standing
/// there, which isn't made again.
#[test]
fn a_tile_left_out_draws_its_rock_and_its_pieces_come_in_with_it() {
    let (dir, _, tiles) = cliffs_whole_and_streamed();
    let _ = std::fs::remove_dir_all(&dir);
    let tile = &tiles[0];
    let spec = &tile.recipe.as_ref().unwrap().source.spec;
    let rocks = tile.rocks.as_ref().unwrap();
    let mut world = flint_ecs::FlintWorld::new();
    let terrain = world.spawn("t").unwrap();
    let keep = |c| on_its_tile(tile, c);
    let (out, out_ids) = spawn_parts(&mut world, terrain, "t", &spec.rock, rocks, &keep, false);
    assert_eq!((out.pieces, out_ids.len()), (0, 0));
    assert!(!out.meshes.is_empty());
    let (_, whole) = spawned_pieces(tile, "t", true);
    let triangles = |s: &Spawned| -> usize { s.meshes.iter().map(|m| m.triangles()).sum() };
    assert_eq!(triangles(&out), triangles(&whole));
    let colliders =
        |world: &flint_ecs::FlintWorld| world.entities_with_components(&["collider"]).len();
    assert_eq!(colliders(&world), 0);
    let (came, came_ids) = spawn_parts(&mut world, terrain, "t", &spec.rock, rocks, &keep, true);
    assert_eq!(came.pieces, whole.pieces);
    assert!(
        came.meshes.is_empty(),
        "a mesh made again: {:?}",
        came.taken_names
    );
    assert!(came.taken_names.is_empty(), "{:?}", came.taken_names);
    assert_eq!(colliders(&world), whole.pieces);
    // Gone, and back: the same names, places and hulls
    let read = |ids: &[flint_core::EntityId], world: &flint_ecs::FlintWorld| {
        ids.iter()
            .map(|&id| {
                (
                    world.get_name(id).unwrap().to_string(),
                    world.get_component(id, "transform").cloned(),
                    world.get_component(id, "collider").cloned(),
                )
            })
            .collect::<Vec<_>>()
    };
    let before = read(&came_ids, &world);
    for id in &came_ids {
        world.despawn(*id).unwrap();
    }
    assert_eq!(colliders(&world), 0);
    let (back, back_ids) = spawn_parts(&mut world, terrain, "t", &spec.rock, rocks, &keep, true);
    assert!(back.taken_names.is_empty(), "{:?}", back.taken_names);
    assert!(read(&back_ids, &world) == before, "not the same rock back");
}

/// No tree is taken for a rock piece, or a rock piece for a tree (#2279):
/// a terrain's children are told apart by its recipe's rule names, so a
/// scatter rule called `rocks` or `rock` is trees.
#[test]
fn rock_and_trees_are_told_apart_by_their_rules_names() {
    let rules = [
        rule("wall", "points = [[0.1, 0.5], [0.9, 0.5]]"),
        rule("slot_2", "points = [[0.5, 0.1], [0.5, 0.9]]"),
    ];
    for (name, part) in [
        ("rock_wall_0", Some(RockPart::Piece)),
        ("rock_wall_17", Some(RockPart::Piece)),
        ("rock_slot_2_3", Some(RockPart::Piece)),
        ("rocks_wall", Some(RockPart::Mesh)),
        ("rocks_slot_2", Some(RockPart::Mesh)),
        // A scatter rule named `rocks`, `rock` or `rock_wall`: trees
        ("rocks_3_4", None),
        ("rock_3_4", None),
        ("rock_wall_3_4", None),
        ("rocks_wallx", None),
        ("rock_wall_", None),
        ("pines_12_40", None),
        ("rock_fin_0", None),
    ] {
        assert_eq!(part_of(&rules, name), part, "{name}");
    }
    assert_eq!(
        part_of(&[], "rock_wall_0"),
        None,
        "a recipe with no rock has none"
    );
}
