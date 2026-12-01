//! Drag to reparent in the scene tree (#1360), through egui: real pointer
//! events on the drawn rows, the drop followed through the viewer's edit
//! path to the saved file and back by undo.

use super::*;
use crate::edits::{FieldEdits, ENTITY, PARENT};
use flint_scene::SceneDocument;

const SCENE: &str = "[scene]\nname = \"Tree\"\n\n\
                     [entities.table]\n\n\
                     [entities.cup]\nparent = \"table\"\n\n\
                     [entities.spoon]\nparent = \"cup\"\n\n\
                     [entities.lamp]\n";

/// The world the scene makes: `table > cup > spoon`, and `lamp` alone
fn world() -> FlintWorld {
    let mut world = FlintWorld::new();
    for name in ["cup", "lamp", "spoon", "table"] {
        world.spawn(name).unwrap();
    }
    world.set_parent_by_name("cup", "table").unwrap();
    world.set_parent_by_name("spoon", "cup").unwrap();
    world
}

/// The drawn text's rects in a frame's shapes, by text
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_string(),
                egui::Rect::from_min_size(t.pos, t.galley.size()),
            )),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

type Drawn = Vec<(String, egui::Rect)>;

/// One frame of the tree alone in a panel: what it asked for, and where
/// each piece of text was drawn.
fn frame(
    ctx: &egui::Context,
    tree: &mut SceneTree,
    events: Vec<egui::Event>,
) -> (Option<Reparent>, Drawn) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(320.0, 480.0),
        )),
        events,
        ..Default::default()
    };
    let mut asked = None;
    let out = flint_widgets::run_headless_frame(ctx, input, |ui| {
        egui::CentralPanel::default().show(ui, |ui| asked = tree.ui(ui));
    });
    (asked, texts(&out.shapes))
}

fn at(drawn: &Drawn, text: &str) -> egui::Pos2 {
    let found = drawn.iter().find(|(t, _)| t == text);
    let names: Vec<&String> = drawn.iter().map(|d| &d.0).collect();
    found
        .unwrap_or_else(|| panic!("no {text:?} in {names:?}"))
        .1
        .center()
}

fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    }
}

/// Press on `from`, move in steps to `to` (a row's text, or the strip's),
/// release there: what the tree asked for on the release.
fn drag(ctx: &egui::Context, tree: &mut SceneTree, from: &str, to: &str) -> Option<Reparent> {
    let (_, drawn) = frame(ctx, tree, vec![]);
    let a = at(&drawn, from);
    frame(
        ctx,
        tree,
        vec![egui::Event::PointerMoved(a), button(a, true)],
    );
    let step = |dy: f32| vec![egui::Event::PointerMoved(a + egui::vec2(0.0, dy))];
    frame(ctx, tree, step(12.0));
    // The strip is there once the drag is: find the target now
    let (_, drawn) = frame(ctx, tree, step(20.0));
    let b = at(&drawn, to);
    frame(ctx, tree, vec![egui::Event::PointerMoved(b)]);
    let (asked, _) = frame(ctx, tree, vec![button(b, false)]);
    frame(ctx, tree, vec![]);
    asked
}

fn parent_in(doc: &SceneDocument, entity: &str) -> Option<String> {
    let file: flint_scene::SceneFile = toml::from_str(&doc.to_string()).unwrap();
    file.entities[entity].parent.clone()
}

fn id(world: &FlintWorld, name: &str) -> EntityId {
    world.get_id(name).unwrap()
}

/// A row dragged onto another becomes its child in the world and in the
/// saved file, and undo puts it back in both.
#[test]
fn a_row_dragged_onto_another_is_reparented_saved_and_undone() {
    let ctx = egui::Context::default();
    let mut world = world();
    let mut tree = SceneTree::new();
    tree.update(&world);
    let mut doc = SceneDocument::from_str(SCENE).unwrap();
    let mut edits = FieldEdits::default();

    // lamp onto cup
    let drop = drag(&ctx, &mut tree, "lamp (unknown)", "cup (unknown)")
        .expect("the drop asked for nothing");
    assert_eq!(
        drop,
        Reparent {
            child: id(&world, "lamp"),
            parent: Some(id(&world, "cup")),
        }
    );
    let edit = crate::app::reparent_edit(&world, drop).unwrap();
    assert_eq!(edit.old_value, toml::Value::String(String::new()));
    assert_eq!(edit.new_value, toml::Value::String("cup".into()));
    let (e, c, f) = (edit.entity_id, &edit.component, &edit.field);
    assert!(edits.set(&mut world, e, c, f, edit.new_value.clone()));
    assert_eq!(
        world.get_parent(id(&world, "lamp")),
        Some(id(&world, "cup"))
    );
    assert!(edits.is_dirty(&world));
    tree.update(&world);
    assert!(
        !tree.can_reparent(e, Some(id(&world, "cup"))),
        "already there"
    );

    // The save writes it, and is clean; the change list names the key
    let plan = edits.plan(&world, &mut doc);
    assert!(plan.failed.is_empty(), "{:?}", plan.failed);
    edits.saved(&plan);
    assert_eq!(parent_in(&doc, "lamp").as_deref(), Some("cup"));
    assert!(!edits.is_dirty(&world));
    let lines = crate::edits::log_lines(&plan, "tree.scene.toml", 1);
    let line: serde_json::Value = serde_json::from_str(lines.trim()).unwrap();
    assert_eq!(line["field"], "parent");
    assert_eq!(line["table"], "entities.lamp");
    assert_eq!(line["old"], "");
    assert_eq!(line["new"], "cup");

    // Undo, by the same path: a root again, dirty, and the save takes the
    // key away, leaving the file as it was
    assert!(edits.set(&mut world, e, c, f, edit.old_value.clone()));
    assert_eq!(world.get_parent(id(&world, "lamp")), None);
    assert!(edits.is_dirty(&world));
    let plan = edits.plan(&world, &mut doc);
    edits.saved(&plan);
    assert_eq!(parent_in(&doc, "lamp"), None);
    assert_eq!(doc.to_string(), SCENE);
}

/// A drop that would make an entity its own ancestor is refused by the
/// tree, the edit and the world alike; the strip under the tree makes a
/// root.
#[test]
fn a_cycle_is_refused_and_the_strip_makes_a_root() {
    let ctx = egui::Context::default();
    let mut world = world();
    let mut tree = SceneTree::new();
    tree.update(&world);
    let mut edits = FieldEdits::default();

    // table onto spoon, its own grandchild
    assert_eq!(
        drag(&ctx, &mut tree, "table (unknown)", "spoon (unknown)"),
        None
    );
    let cycle = Reparent {
        child: id(&world, "table"),
        parent: Some(id(&world, "spoon")),
    };
    assert!(!tree.can_reparent(cycle.child, cycle.parent));
    assert!(!tree.can_reparent(cycle.child, Some(cycle.child)));
    assert!(crate::app::reparent_edit(&world, cycle).is_none());
    let spoon = toml::Value::String("spoon".into());
    assert!(!edits.set(&mut world, cycle.child, ENTITY, PARENT, spoon));
    assert_eq!(world.get_parent(id(&world, "table")), None);
    assert!(!edits.is_dirty(&world));

    // spoon onto the strip: a root
    assert_eq!(
        drag(&ctx, &mut tree, "spoon (unknown)", "Drop here: no parent"),
        Some(Reparent {
            child: id(&world, "spoon"),
            parent: None,
        })
    );
}
