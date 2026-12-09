//! What styles exist and what they take, for agents and people (#303):
//! `flint render --list-styles` prints [`catalog_text`], and with `--json`
//! the [`catalog`] as JSON. Everything comes from the registry's
//! descriptors, so a new style (built-in or a `styles/<name>.shader.toml`
//! once [`StyleRegistry::load_dir`](super::StyleRegistry::load_dir) has run through a style source) appears with
//! no change here.

use super::{is_builtin, ChoiceScope, StyleDescriptor, StyleRegistry, StyleStage};
use flint_core::project::AssetScope;
use serde::Serialize;
use std::path::Path;

/// One registered style, as listed.
#[derive(Debug, Clone, Serialize)]
pub struct StyleListing {
    pub name: String,
    pub label: String,
    /// `"hdr"` (linear, before fog/bloom/tonemap) or `"display"` (after
    /// the composite, at output resolution).
    pub stage: &'static str,
    /// `"builtin"`, `"package"` for a style package's (ADR 0143, #1915:
    /// `package` names it), `"game"` for a Rust style a game binary
    /// registered ([`register`](super::register), #419), or `"user"` for a
    /// `styles/<name>.shader.toml`.
    pub source: &'static str,
    /// The package a `"package"` style came with (`invert`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package: Option<&'static str>,
    /// Where a scene sets it: `[post_process.styles.<name>]`.
    pub table: String,
    /// The component an entity takes the style with (per-entity styles).
    pub component: Option<String>,
    /// Whether it leaves other styles' entities (#384); false for the
    /// debug views and display bloom, which draw over everything.
    pub yields: bool,
    /// Whether it reads the entity style mask.
    pub uses_mask: bool,
    pub params: Vec<ParamListing>,
    pub options: Vec<OptionListing>,
    /// The colours (#315): a key a scene writes as `[r, g, b]` or
    /// `"#rrggbb"`, over three of `params` (`tint` over `tint_r/g/b`).
    pub colors: Vec<ColorListing>,
}

/// One colour setting.
#[derive(Debug, Clone, Serialize)]
pub struct ColorListing {
    /// The key a scene writes (`tint`).
    pub key: String,
    /// Display values, 0..1 per channel.
    pub default: [f32; 3],
    /// The parameters underneath, red, green, blue.
    pub channels: [String; 3],
    pub label: String,
    pub help: String,
}

/// One numeric parameter.
#[derive(Debug, Clone, Serialize)]
pub struct ParamListing {
    pub name: String,
    /// The key a scene writes in the style's table (the same as `name`).
    pub key: String,
    pub default: f32,
    /// The F4 menu's range. A value outside it is taken as written.
    pub min: f32,
    pub max: f32,
    /// Whole numbers only (a cell size, a count).
    pub integer: bool,
    /// The colour this is a channel of (`tint` for `tint_r`), if any.
    pub color: Option<String>,
    pub label: String,
    pub help: String,
}

/// One named choice (a string in the table).
#[derive(Debug, Clone, Serialize)]
pub struct OptionListing {
    pub name: String,
    pub default: String,
    /// The values offered; empty means any text (a file or set name).
    pub choices: Vec<String>,
    /// The choices were found beside the scene (its palettes, its fonts, a
    /// font's ramps; #322), and a name outside them is still the style's
    /// to resolve (a file path).
    pub open: bool,
    pub label: String,
    pub help: String,
}

/// Every registered style, in registration order.
pub fn catalog(styles: &StyleRegistry) -> Vec<StyleListing> {
    catalog_for(styles, None)
}

/// [`catalog`] with the choices a scene in `scene_dir` can see (its
/// palettes and glyph sets, #322), by its project's search; with no scene,
/// the working directory's, as a renderer with no scene searches.
pub fn catalog_for(styles: &StyleRegistry, scene_dir: Option<&Path>) -> Vec<StyleListing> {
    let assets = AssetScope::for_dir(scene_dir.unwrap_or(Path::new(".")));
    catalog_in(styles, &assets)
}

/// [`catalog`] with the choices found from `assets`, for a host that holds
/// the scene's project.
pub fn catalog_in(styles: &StyleRegistry, assets: &AssetScope) -> Vec<StyleListing> {
    styles
        .iter()
        .map(|d| listing_in(styles, d, Some(assets)))
        .collect()
}

/// One style's listing; `styles` says whether it is a game's.
pub fn listing(styles: &StyleRegistry, d: &StyleDescriptor) -> StyleListing {
    listing_in(styles, d, None)
}

/// One style's listing, its found choices searched for from `assets`.
pub fn listing_in(
    styles: &StyleRegistry,
    d: &StyleDescriptor,
    assets: Option<&AssetScope>,
) -> StyleListing {
    let scope = ChoiceScope::defaults(assets);
    let help = |name: &str| d.help_for(name).to_string();
    StyleListing {
        name: d.name.to_string(),
        label: d.label.to_string(),
        stage: match d.stage {
            StyleStage::Hdr => "hdr",
            StyleStage::Display => "display",
        },
        source: if is_builtin(d.name) {
            "builtin"
        } else if styles.package_of(d.name).is_some() {
            "package"
        } else if styles.is_game_style(d.name) {
            "game"
        } else {
            "user"
        },
        package: styles.package_of(d.name),
        table: format!("[post_process.styles.{}]", d.name),
        component: d.component.map(str::to_string),
        yields: d.yields,
        uses_mask: d.uses_mask.ever(),
        params: d
            .params
            .iter()
            .map(|p| ParamListing {
                name: p.name.to_string(),
                key: p.name.to_string(),
                default: p.default,
                min: p.min,
                max: p.max,
                integer: d.is_integer(p.name),
                color: d.color_of(p.name).map(|c| c.base.to_string()),
                label: d.label_for(p.name),
                help: help(p.name),
            })
            .collect(),
        options: d
            .options
            .iter()
            .map(|o| OptionListing {
                name: o.name.to_string(),
                default: o.default.to_string(),
                choices: o.choices_in(&scope),
                open: o.discover.is_some(),
                label: d.label_for(o.name),
                help: help(o.name),
            })
            .collect(),
        colors: d
            .colors()
            .into_iter()
            .map(|c| ColorListing {
                key: c.base.to_string(),
                default: c.default_rgb(),
                channels: c.channels.map(|p| p.name.to_string()),
                label: d.label_for(c.base),
                help: help(c.base),
            })
            .collect(),
    }
}

/// [`catalog`] for a terminal: one block per style.
pub fn catalog_text(styles: &StyleRegistry) -> String {
    catalog_text_for(styles, None)
}

/// [`catalog_for`] for a terminal.
pub fn catalog_text_for(styles: &StyleRegistry, scene_dir: Option<&Path>) -> String {
    catalog_text_of(catalog_for(styles, scene_dir))
}

/// [`catalog_in`] for a terminal.
pub fn catalog_text_in(styles: &StyleRegistry, assets: &AssetScope) -> String {
    catalog_text_of(catalog_in(styles, assets))
}

fn catalog_text_of(listings: Vec<StyleListing>) -> String {
    let mut out = String::new();
    for s in listings {
        let mut tags = vec![s.stage.to_string(), s.source.to_string()];
        if let Some(c) = &s.component {
            tags.push(format!("per-entity: {c}"));
        }
        if !s.yields {
            tags.push("draws over entities".into());
        }
        if s.uses_mask {
            tags.push("reads mask".into());
        }
        out.push_str(&format!("{} ({}) [{}]\n", s.name, s.label, tags.join(", ")));
        out.push_str(&format!("  {}\n", s.table));
        if s.params.is_empty() && s.options.is_empty() {
            out.push_str("  (no settings)\n");
        }
        let width = s
            .params
            .iter()
            .map(|p| p.key.len())
            .chain(s.options.iter().map(|o| o.name.len()))
            .max()
            .unwrap_or(0);
        for o in &s.options {
            let choices = if o.choices.is_empty() {
                "<text>".to_string()
            } else if o.open {
                format!("{}|<name>", o.choices.join("|"))
            } else {
                o.choices.join("|")
            };
            out.push_str(&format!(
                "  {:width$}  \"{}\"  {}{}\n",
                o.name,
                o.default,
                choices,
                tail(&o.help)
            ));
        }
        for p in &s.params {
            // A colour's channels are listed as the colour, where red stands
            if let Some(key) = &p.color {
                let c = s.colors.iter().find(|c| &c.key == key);
                if let Some(c) = c.filter(|c| c.channels[0] == p.name) {
                    let [r, g, b] = c.default.map(num);
                    out.push_str(&format!(
                        "  {:width$}  [{r}, {g}, {b}]  colour, or \"#rrggbb\"{}\n",
                        c.key,
                        tail(&c.help)
                    ));
                }
                continue;
            }
            let int = if p.integer { ", integer" } else { "" };
            out.push_str(&format!(
                "  {:width$}  {}  [{} .. {}{}]{}\n",
                p.key,
                num(p.default),
                num(p.min),
                num(p.max),
                int,
                tail(&p.help)
            ));
        }
        out.push('\n');
    }
    out.push_str(
        "Every table also takes `enabled` and `order = <n>` (lower runs first in its stage).\n\
         Try one with `flint render <scene> --style <name>:<key>=<value>`; `--json` for this as JSON.\n",
    );
    out
}

fn tail(help: &str) -> String {
    if help.is_empty() {
        String::new()
    } else {
        format!("  — {help}")
    }
}

/// `4` rather than `4.0`, `0.35` as written.
fn num(n: f32) -> String {
    if n.fract() == 0.0 && n.abs() < 1e7 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stylize::builtins;

    #[test]
    fn lists_hdr_swatch_and_invert_with_stages_and_ranges() {
        let all = catalog(&crate::style_swatch::registry());
        let hdr_swatch = all.iter().find(|s| s.name == "hdr_swatch").unwrap();
        assert_eq!(hdr_swatch.stage, "hdr");
        let radius = hdr_swatch
            .params
            .iter()
            .find(|p| p.name == "radius")
            .unwrap();
        assert_eq!((radius.min, radius.max, radius.default), (1.0, 8.0, 4.0));
        // Its table key since #298
        assert_eq!(radius.key, "radius");
        assert_eq!(hdr_swatch.table, "[post_process.styles.hdr_swatch]");
        assert!(radius.integer);
        let invert = all.iter().find(|s| s.name == "style_swatch").unwrap();
        assert_eq!(invert.stage, "display");
        assert!(invert.params.iter().any(|p| p.name == "amount"));
        assert_eq!(invert.table, "[post_process.styles.style_swatch]");
    }

    #[test]
    fn json_parses_and_lists_every_style() {
        // The registry is this test's own (#742): nothing beside it adds
        let json = serde_json::to_string(&catalog(&crate::stylize::StyleRegistry::new())).unwrap();
        let back: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(back.as_array().unwrap().len(), builtins().len());
    }

    #[test]
    fn hdr_swatch_lists_the_keys_style_takes() {
        // Every listed key is one `--style hdr_swatch:` accepts
        let hdr_swatch = catalog(&crate::style_swatch::registry())
            .into_iter()
            .find(|s| s.name == "hdr_swatch")
            .unwrap();
        for p in &hdr_swatch.params {
            let spec = format!("hdr_swatch:{}={}", p.name, p.default);
            assert!(
                super::super::StyleSpec::parse(&spec, &crate::style_swatch::registry()).is_ok(),
                "{spec}"
            );
        }
    }

    #[test]
    fn a_colour_is_listed_once_by_its_key() {
        let ascii = listing(
            &crate::style_swatch::registry(),
            &crate::style_swatch::GLYPH,
        );
        // The tint (ASCII's edge ink colour beside it, #351, is its
        // package's to list since #1982)
        assert_eq!(ascii.colors.len(), 1);
        let tint = &ascii.colors[0];
        assert_eq!(tint.key, "tint");
        assert_eq!(tint.default, [0.35, 1.0, 0.45]);
        assert_eq!(
            tint.channels,
            ["tint_r", "tint_g", "tint_b"].map(String::from)
        );
        let g = ascii.params.iter().find(|p| p.name == "tint_g").unwrap();
        assert_eq!(g.color.as_deref(), Some("tint"));
        let text = catalog_text(&crate::style_swatch::registry());
        assert!(text.contains("[0.35, 1, 0.45]  colour"), "{text}");
        assert!(!text.contains("  tint_r "), "{text}");
    }

    #[test]
    fn text_names_every_style() {
        let registered = builtins();
        let text = catalog_text(&crate::stylize::StyleRegistry::new());
        for d in registered {
            assert!(text.contains(&format!("{} (", d.name)), "{}", d.name);
        }
    }
}
