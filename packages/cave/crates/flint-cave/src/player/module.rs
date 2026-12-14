//! The `cave` script module: questions a script asks of the cave's own
//! field. The wall a diver bumps is the collider's and the wall they see
//! is the mesh's, but how far away it is, in every direction at once, is
//! the field's to say, exactly and for a few dozen operations.

use super::SceneCave;
use flint_script::api::builder::kind::{Bool, Map as MapKind, Num, Str};
use flint_script::api::Module;
use flint_script::ScriptModule;
use rhai::{Dynamic, Map};

/// The module's name.
pub const MODULE: &str = "cave";

/// The `cave` module, declared by the package and enabled by its
/// subsystem in a scene that has a cave.
pub struct CaveModule;

pub static CAVE_MODULE: CaveModule = CaveModule;

fn xyz(p: [f32; 3]) -> Map {
    let mut map = Map::new();
    map.insert("x".into(), Dynamic::from_float(p[0] as f64));
    map.insert("y".into(), Dynamic::from_float(p[1] as f64));
    map.insert("z".into(), Dynamic::from_float(p[2] as f64));
    map
}

impl ScriptModule for CaveModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the scene has a cave"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "cave_distance",
            "Metres of open space from world (x, y, z) to the cave's nearest wall: negative inside the rock.",
        )
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .returns(Num, "metres; 1000.0 without a cave")
        .run(|call, (x, y, z)| {
            match &call.ctx().module_state.get_mut::<SceneCave>().0 {
                Some(cave) => -cave.field.distance([x as f32, y as f32, z as f32]) as f64,
                None => 1000.0,
            }
        });

        m.func(
            "cave_normal",
            "The way from the cave's nearest wall into the open at world (x, y, z).",
        )
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .returns(
            MapKind,
            "#{x, y, z}, unit length; #{0, 1, 0} without a cave",
        )
        .run(
            |call, (x, y, z)| match &call.ctx().module_state.get_mut::<SceneCave>().0 {
                Some(cave) => {
                    let g = cave.field.gradient([x as f32, y as f32, z as f32]);
                    xyz([-g[0], -g[1], -g[2]])
                }
                None => xyz([0.0, 1.0, 0.0]),
            },
        );

        m.func(
            "cave_has_place",
            "Whether the cave's recipe names a place: a room, a passage (its start, and `<name>_end`) or a [[place]].",
        )
        .arg("name", Str)
        .returns(Bool, "true when it does")
        .run(|call, (name,)| {
            call.ctx()
                .module_state
                .get_mut::<SceneCave>()
                .0
                .as_ref()
                .is_some_and(|cave| cave.field.place(name.as_str()).is_some())
        });

        m.func(
            "cave_place",
            "Where a place the cave's recipe names is: a room's middle, a passage's start (`<name>_end` its end) or a [[place]].",
        )
        .arg("name", Str)
        .returns(MapKind, "#{x, y, z}; #{0, 0, 0} for a name the recipe lacks (ask cave_has_place)")
        .run(|call, (name,)| {
            let at = call
                .ctx()
                .module_state
                .get_mut::<SceneCave>()
                .0
                .as_ref()
                .and_then(|cave| cave.field.place(name.as_str()));
            xyz(at.unwrap_or_default())
        });
    }
}
