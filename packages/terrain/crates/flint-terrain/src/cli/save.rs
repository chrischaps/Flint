//! The terrain editor's save (#1855): only what the editor changed is
//! written into the recipe as it lies on disk.
//!
//! `TerrainSpec::save` serializes the whole spec, which drops every comment
//! and blank line, sorts nothing back where it was and writes each default
//! the file left out, so one save turned a commented recipe (the Mountain's)
//! into a key dump. Here the spec as the editor loaded it and the spec as it
//! is now are each serialized, and only where they differ is the file's
//! `toml_edit` document patched: a changed value replaced in place (its
//! comment and spacing kept), a key the editor dropped removed, a new one
//! added to its table (a table the file hasn't, made). Everything else,
//! a key nothing reads among it, is left byte for byte, as the procgen
//! previewers' and the particle editor's saves leave theirs.

use crate::spec::{TerrainSpec, TextureLayer};
use toml_edit::{DocumentMut, Item, TableLike};

/// The recipe `text` (the file as it lies on disk) with what changed from
/// `saved` (the spec as loaded or last saved) to `live` written into it.
/// A `text` that is empty or doesn't parse is `live` written whole.
pub(crate) fn patched(
    text: &str,
    saved: &TerrainSpec,
    live: &TerrainSpec,
) -> Result<String, String> {
    let live = settled(saved, live);
    let whole = || toml::to_string_pretty(&live).map_err(|e| e.to_string());
    let Ok(mut doc) = text.parse::<DocumentMut>() else {
        return whole();
    };
    if text.trim().is_empty() {
        return whole();
    }
    let value = |s: &TerrainSpec| match toml::Value::try_from(s) {
        Ok(toml::Value::Table(t)) => Ok(t),
        Ok(_) => Err("a recipe must be a table".to_string()),
        Err(e) => Err(e.to_string()),
    };
    patch_table(doc.as_table_mut(), &value(saved)?, &value(&live)?);
    let out = doc.to_string();
    // toml_edit writes `\n`; a `\r\n` file stays `\r\n`, or every line moves
    Ok(if text.contains("\r\n") {
        out.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        out
    })
}

/// `live` with each layer's `normal` and `triplanar` written as `saved`
/// wrote them where they mean the same: the panel clears an empty normal
/// to unset and an unticked triplanar to unset, so a recipe's own
/// `triplanar = false` (or `normal = ""`) isn't taken out by a save that
/// didn't change it.
fn settled(saved: &TerrainSpec, live: &TerrainSpec) -> TerrainSpec {
    let mut live = live.clone();
    let pairs = [
        (
            &saved.textures.layers.layer0,
            &mut live.textures.layers.layer0,
        ),
        (
            &saved.textures.layers.layer1,
            &mut live.textures.layers.layer1,
        ),
        (
            &saved.textures.layers.layer2,
            &mut live.textures.layers.layer2,
        ),
        (
            &saved.textures.layers.layer3,
            &mut live.textures.layers.layer3,
        ),
    ];
    for (was, now) in pairs {
        let (Some(was), Some(now)) = (was, now.as_mut()) else {
            continue;
        };
        settle_layer(was, now);
    }
    live
}

fn settle_layer(was: &TextureLayer, now: &mut TextureLayer) {
    if was.normal.as_deref().unwrap_or("") == now.normal.as_deref().unwrap_or("") {
        now.normal.clone_from(&was.normal);
    }
    if was.triplanar.unwrap_or(false) == now.triplanar.unwrap_or(false) {
        now.triplanar = was.triplanar;
    }
}

/// Equal as saved: an integer and a float of the same number are one.
fn same(a: &toml::Value, b: &toml::Value) -> bool {
    use toml::Value as V;
    match (a, b) {
        (V::Integer(i), V::Float(f)) | (V::Float(f), V::Integer(i)) => *i as f64 == *f,
        (V::Array(x), V::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (V::Table(x), V::Table(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w)))
        }
        _ => a == b,
    }
}

/// Patch `table` (the file's) by what changed from `old` to `new`.
fn patch_table(table: &mut dyn TableLike, old: &toml::Table, new: &toml::Table) {
    for key in old.keys().filter(|k| !new.contains_key(*k)) {
        table.remove(key);
    }
    for (key, nv) in new {
        let ov = old.get(key);
        if ov.is_some_and(|ov| same(ov, nv)) {
            continue;
        }
        match table.get_mut(key) {
            Some(item) => patch_item(item, ov, nv),
            None => insert(table, key, nv),
        }
    }
}

/// `key = nv` into a table the file doesn't have it in: a table a table
/// (`[textures.layers.layer2]`), made implicit when it holds only tables,
/// so the file gains a header, not an empty `[textures.layers]`.
fn insert(table: &mut dyn TableLike, key: &str, nv: &toml::Value) {
    match nv {
        toml::Value::Table(nt) => {
            let mut made = toml_edit::Table::new();
            made.set_implicit(nt.values().all(|v| v.is_table()));
            patch_table(&mut made, &toml::Table::new(), nt);
            table.insert(key, Item::Table(made));
        }
        // A list of tables as tables of their own (a scatter rule's first
        // `[[scatter.falloff]]`, #1989), not one inline line
        toml::Value::Array(na) if !na.is_empty() && na.iter().all(|v| v.is_table()) => {
            let mut aot = toml_edit::ArrayOfTables::new();
            for v in na {
                if let toml::Value::Table(t) = v {
                    let mut made = toml_edit::Table::new();
                    patch_table(&mut made, &toml::Table::new(), t);
                    aot.push(made);
                }
            }
            table.insert(key, Item::ArrayOfTables(aot));
        }
        _ => {
            table.insert(key, Item::Value(edit_value(nv)));
        }
    }
}

fn patch_item(item: &mut Item, old: Option<&toml::Value>, new: &toml::Value) {
    use toml::Value as V;
    match (old, new) {
        (Some(V::Table(ot)), V::Table(nt)) => {
            if let Some(t) = item.as_table_like_mut() {
                patch_table(t, ot, nt);
                return;
            }
        }
        // The editor's height layers and splat rules keep their places:
        // an edit of one patches that table, a list grown or shrunk is
        // written again
        (Some(V::Array(oa)), V::Array(na)) if oa.len() == na.len() => {
            if let Some(aot) = item.as_array_of_tables_mut() {
                if aot.len() == oa.len() {
                    for (i, (o, n)) in oa.iter().zip(na).enumerate() {
                        if let (Some(t), V::Table(ot), V::Table(nt)) = (aot.get_mut(i), o, n) {
                            patch_table(t, ot, nt);
                        }
                    }
                    return;
                }
            }
        }
        // A table the file has and the old spec didn't serialize: each of
        // the new one's keys written into it
        (None, V::Table(nt)) => {
            if let Some(t) = item.as_table_like_mut() {
                patch_table(t, &toml::Table::new(), nt);
                return;
            }
        }
        _ => {}
    }
    if let (Some(v), false) = (item.as_value_mut(), new.is_table()) {
        let decor = v.decor().clone();
        *v = edit_value(new);
        *v.decor_mut() = decor;
        return;
    }
    match new {
        V::Array(na) if na.iter().all(|v| v.is_table()) && item.is_array_of_tables() => {
            let mut aot = toml_edit::ArrayOfTables::new();
            for v in na {
                if let V::Table(t) = v {
                    let mut made = toml_edit::Table::new();
                    patch_table(&mut made, &toml::Table::new(), t);
                    aot.push(made);
                }
            }
            *item = Item::ArrayOfTables(aot);
        }
        V::Table(nt) => {
            let mut made = toml_edit::Table::new();
            patch_table(&mut made, &toml::Table::new(), nt);
            *item = Item::Table(made);
        }
        _ => *item = Item::Value(edit_value(new)),
    }
}

/// `v` as `toml_edit` writes it. A float that is an `f32` (every number
/// the spec holds but the seed) is written as the `f32` prints, so a
/// roughness dragged to 0.15 is `0.15`, not `0.15000000596046448`.
fn edit_value(v: &toml::Value) -> toml_edit::Value {
    use toml::Value as V;
    match v {
        V::String(s) => s.as_str().into(),
        V::Integer(i) => (*i).into(),
        V::Float(f) => {
            let narrow = *f as f32;
            if f64::from(narrow) == *f && narrow.is_finite() {
                narrow.to_string().parse::<f64>().unwrap_or(*f).into()
            } else {
                (*f).into()
            }
        }
        V::Boolean(b) => (*b).into(),
        V::Datetime(d) => d
            .to_string()
            .parse::<toml_edit::Datetime>()
            .map_or_else(|_| d.to_string().into(), toml_edit::Value::from),
        V::Array(a) => {
            let mut arr = toml_edit::Array::new();
            for x in a {
                arr.push(edit_value(x));
            }
            toml_edit::Value::Array(arr)
        }
        V::Table(t) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, x) in t {
                inline.insert(k, edit_value(x));
            }
            toml_edit::Value::InlineTable(inline)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recipe as an author writes one: comments, blank lines, keys in
    /// their own order, defaults left out, a layer with surfaces.
    const SNOW: &str = r#"# Snow over rock
[meta]
name = "snow"
version = "1.0.0"

[seed]
mode = "fixed"
value = 7

[geometry]
width = 64.0
depth = 64.0
height_scale = 12.0
resolution = 65

[textures]
roughness = 0.9 # matt, mostly

# Powder: rippled
[textures.layers.layer0]
path = "powder.png"
normal = "ripples_normal.png"

# Ice, glossy
[textures.layers.layer1]
path = "ice.png"
triplanar = false

[[height_layers]]
op = "noise"
noise_type = "perlin"
amplitude = 1.0

[[splat_rules]]
layer = 1
slope_min = 0.7
"#;

    fn spec(text: &str) -> TerrainSpec {
        TerrainSpec::parse_checked(text).expect("parses").0
    }

    fn save(text: &str, edit: impl FnOnce(&mut TerrainSpec)) -> String {
        let saved = spec(text);
        let mut live = saved.clone();
        edit(&mut live);
        patched(text, &saved, &live).expect("patches")
    }

    #[test]
    fn nothing_changed_writes_the_file_back_byte_for_byte() {
        assert_eq!(save(SNOW, |_| {}), SNOW);
    }

    #[test]
    fn a_layers_roughness_is_one_line_added_under_that_layer() {
        let out = save(SNOW, |s| {
            s.textures.layers.layer1.as_mut().unwrap().roughness = Some(0.15);
        });
        let want = SNOW.replace(
            "path = \"ice.png\"\ntriplanar = false\n",
            "path = \"ice.png\"\ntriplanar = false\nroughness = 0.15\n",
        );
        assert_eq!(out, want);
        assert_eq!(
            spec(&out).textures.layers.layer1.unwrap().roughness,
            Some(0.15)
        );
    }

    #[test]
    fn a_roughness_dragged_to_a_slider_step_is_written_as_typed() {
        // The slider's f64 step narrowed to the field's f32
        let dragged = (0.15f64 / 0.01).round() * 0.01;
        let out = save(SNOW, |s| {
            s.textures.layers.layer0.as_mut().unwrap().roughness = Some(dragged as f32);
        });
        assert!(
            out.contains("normal = \"ripples_normal.png\"\nroughness = 0.15\n"),
            "{out}"
        );
    }

    #[test]
    fn unsetting_a_layers_roughness_takes_its_line_out() {
        let text = SNOW.replace(
            "path = \"powder.png\"\n",
            "path = \"powder.png\"\nroughness = 0.95\n",
        );
        let out = save(&text, |s| {
            s.textures.layers.layer0.as_mut().unwrap().roughness = None
        });
        assert_eq!(out, SNOW);
    }

    #[test]
    fn a_changed_value_keeps_its_comment() {
        let out = save(SNOW, |s| s.textures.roughness = 0.5);
        assert_eq!(
            out,
            SNOW.replace("roughness = 0.9 # matt", "roughness = 0.5 # matt")
        );
    }

    #[test]
    fn an_unticked_triplanar_the_file_wrote_false_stays_false() {
        // The panel writes an unticked box as unset
        let out = save(SNOW, |s| {
            s.textures.layers.layer1.as_mut().unwrap().triplanar = None
        });
        assert_eq!(out, SNOW);
        let out = save(SNOW, |s| {
            s.textures.layers.layer1.as_mut().unwrap().triplanar = Some(true)
        });
        assert_eq!(out, SNOW.replace("triplanar = false", "triplanar = true"));
    }

    #[test]
    fn a_new_layer_is_a_table_of_its_own() {
        let out = save(SNOW, |s| {
            s.textures.layers.layer3 = Some(TextureLayer {
                path: "rock.png".into(),
                label: "Rock".into(),
                triplanar: Some(true),
                ..Default::default()
            });
        });
        assert!(
            out.starts_with(&SNOW[..SNOW.find("[[height_layers]]").unwrap()]),
            "{out}"
        );
        let layer = spec(&out).textures.layers.layer3.expect("the new layer");
        assert_eq!(
            (layer.path.as_str(), layer.triplanar),
            ("rock.png", Some(true))
        );
        assert!(out.contains("[textures.layers.layer3]\n"), "{out}");
        assert!(!out.contains("[textures.layers]\n"), "{out}");
    }

    #[test]
    fn a_height_layers_edit_patches_that_layer() {
        let out = save(SNOW, |s| {
            if let crate::spec::HeightLayer::Noise(n) = &mut s.height_layers[0] {
                n.amplitude = 0.5;
            }
        });
        assert_eq!(out, SNOW.replace("amplitude = 1.0", "amplitude = 0.5"));
    }

    /// #1989: a stand added to a scatter rule in the editor is written
    /// under the rule as `[[scatter.falloff]]`, and the file reads it back.
    #[test]
    fn a_scatter_rules_new_falloff_is_written_under_it() {
        let text = format!("{SNOW}\n[[scatter]]\nname = \"pines\"\nmodel = \"pine\"\n");
        let out = save(&text, |s| {
            s.scatter[0].falloff.push(crate::spec::FalloffLayer {
                shape: crate::spec::FalloffShape::Radial,
                radius: 0.1,
                ..Default::default()
            })
        });
        assert!(out.starts_with(&text), "{out}");
        assert!(out.contains("\n[[scatter.falloff]]\n"), "{out}");
        assert!(out.contains("shape = \"radial\"\n"), "{out}");
        let read = spec(&out);
        assert_eq!(read.scatter[0].falloff.len(), 1);
        assert_eq!(read.scatter[0].falloff[0].radius, 0.1);
        // And a change to it patches that line
        let again = save(&out, |s| s.scatter[0].falloff[0].invert = true);
        assert_eq!(again, out.replace("invert = false", "invert = true"));
    }

    #[test]
    fn a_windows_file_stays_windows() {
        let text = SNOW.replace('\n', "\r\n");
        let out = save(&text, |s| {
            s.textures.layers.layer1.as_mut().unwrap().roughness = Some(0.15)
        });
        assert!(!out.replace("\r\n", "").contains('\n'), "{out}");
        assert!(out.contains("roughness = 0.15\r\n"));
    }

    /// #1855's done-when on the package's own example: the Mountain's ice
    /// set to 0.15 is that one line changed, its 250 lines of comments and
    /// recipe left alone.
    #[test]
    fn the_mountains_ice_at_015_is_one_line_of_the_mountain() {
        // The terrain package's example (`packages/terrain/examples/`)
        let text = include_str!("../../../../../terrain/examples/mountain/mountain.terrain.toml");
        let out = save(text, |s| {
            s.textures.layers.layer2.as_mut().unwrap().roughness = Some(0.15);
        });
        let changed: Vec<(&str, &str)> = text
            .lines()
            .zip(out.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed, [("roughness = 0.2", "roughness = 0.15")]);
        assert_eq!(text.lines().count(), out.lines().count());
    }

    #[test]
    fn a_key_nothing_reads_is_kept() {
        let text = SNOW.replace("[geometry]\n", "[geometry]\nwidht = 3.0\n");
        let out = save(&text, |s| s.geometry.height_scale = 20.0);
        assert!(
            out.contains("widht = 3.0\n") && out.contains("height_scale = 20.0\n"),
            "{out}"
        );
    }
}
