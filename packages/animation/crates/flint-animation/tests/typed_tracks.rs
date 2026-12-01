//! Typed property tracks (#1664, ADR 0139 section 13): a clip writes a
//! field in its own type. A cutout rig's draw order is a stepped track on
//! `sprite.layer`, an integer; an attachment swap is a stepped track on
//! the part's `sprite.texture` (a string) and its `source_rect` (a vec4).
//! Played through `AnimationSystem` as the player plays it, and read where
//! the renderer reads it: the entity's `sprite`.

use flint_animation::clip::AnimationClip;
use flint_animation::AnimationSystem;
use flint_core::components as comp;
use flint_ecs::FlintWorld;
use flint_runtime::RuntimeSystem;

const DT: f64 = 1.0 / 60.0;

/// A hand that comes to the front at 0.5 s and closes into a fist at 1 s.
const HAND: &str = r#"
name = "grab"
duration = 1.5

[[tracks]]
interpolation = "Step"
target = { type = "Field", component = "sprite", field = "layer", kind = "int" }
keyframes = [
    { time = 0.0, value = 1 },
    { time = 0.5, value = 4 },
]

[[tracks]]
target = { type = "Field", component = "sprite", field = "texture", kind = "string" }
keyframes = [
    { time = 0.0, value = "hand_open.png" },
    { time = 1.0, value = "hand_fist.png" },
]

[[tracks]]
interpolation = "Step"
target = { type = "Field", component = "sprite", field = "source_rect", kind = "vec4" }
keyframes = [
    { time = 0.0, value = [0, 0, 32, 32] },
    { time = 1.0, value = [32, 0, 32, 32] },
]

[[tracks]]
target = { type = "Field", component = "sprite", field = "opacity", kind = "float" }
keyframes = [
    { time = 0.0, value = 0 },
    { time = 1.0, value = 1 },
]
"#;

struct Hand {
    world: FlintWorld,
    system: AnimationSystem,
    hand: flint_core::EntityId,
}

impl Hand {
    fn new() -> Self {
        let mut world = FlintWorld::new();
        let hand = world.spawn("hand").unwrap();
        world
            .set_component(
                hand,
                comp::ANIMATOR,
                toml::from_str("clip = \"grab\"\nautoplay = true").unwrap(),
            )
            .unwrap();
        world
            .set_component(hand, "sprite", toml::from_str("layer = 1").unwrap())
            .unwrap();
        let mut system = AnimationSystem::new();
        system.add_property_clip(toml::from_str::<AnimationClip>(HAND).unwrap());
        system.initialize(&mut world).unwrap();
        Hand {
            world,
            system,
            hand,
        }
    }

    /// Play until `seconds` in.
    fn until(&mut self, seconds: f64) {
        let frames = (seconds / DT).round() as usize;
        for _ in 0..frames {
            self.system.update(&mut self.world, DT).unwrap();
        }
    }

    fn sprite(&self, field: &str) -> toml::Value {
        let comps = self.world.get_components(self.hand).unwrap();
        comps
            .get("sprite")
            .and_then(|s| s.get(field))
            .cloned()
            .unwrap_or_else(|| panic!("the sprite has no {field}"))
    }
}

#[test]
fn a_stepped_track_writes_sprite_layer_as_an_integer() {
    let mut hand = Hand::new();
    hand.until(0.25);
    assert_eq!(hand.sprite("layer"), toml::Value::Integer(1));
    hand.until(0.5);
    assert_eq!(
        hand.sprite("layer"),
        toml::Value::Integer(4),
        "an integer, not 4.0: the schema's `layer` is an i32"
    );
}

#[test]
fn an_attachment_swaps_its_texture_and_rect_on_the_key() {
    let mut hand = Hand::new();
    hand.until(0.75);
    // The string track is `Linear` (the default), and still steps
    assert_eq!(hand.sprite("texture").as_str(), Some("hand_open.png"));
    let rect = |hand: &Hand| flint_core::toml_util::toml_vec4(&hand.sprite("source_rect")).unwrap();
    assert_eq!(rect(&hand), [0.0, 0.0, 32.0, 32.0]);
    hand.until(0.5);
    assert_eq!(hand.sprite("texture").as_str(), Some("hand_fist.png"));
    assert_eq!(rect(&hand), [32.0, 0.0, 32.0, 32.0]);
}

#[test]
fn a_float_field_still_blends() {
    let mut hand = Hand::new();
    hand.until(0.5);
    let opacity = hand.sprite("opacity");
    assert!(matches!(opacity, toml::Value::Float(_)), "{opacity:?}");
    let v = flint_core::toml_util::toml_f64(&opacity).unwrap();
    assert!((v - 0.5).abs() < 0.02, "half way: {v}");
}

#[test]
fn a_key_of_the_wrong_type_names_itself() {
    let bad = HAND.replacen("value = 4", "value = 4.5", 1);
    let err = toml::from_str::<AnimationClip>(&bad)
        .unwrap_err()
        .to_string();
    assert!(err.contains("keyframe 1's value"), "{err}");
    assert!(err.contains("an integer"), "{err}");
}

#[test]
fn a_clip_writes_back_as_it_reads() {
    let clip = toml::from_str::<AnimationClip>(HAND).unwrap();
    let again = toml::from_str::<AnimationClip>(&toml::to_string(&clip).unwrap()).unwrap();
    assert_eq!(clip.tracks, again.tracks);
}
