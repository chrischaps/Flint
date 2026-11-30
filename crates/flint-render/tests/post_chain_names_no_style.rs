//! #1912 (ADR 0143 section 1): the post chain reads no style type. Its
//! code (the pipelines and resources, the passes, the hand-off targets,
//! and the recording in `scene_renderer/post_chain.rs`) names nothing of
//! the style frame: no `Style*` type and no path through `stylize`,
//! `style_mask`, `style_albedo`, `entity_style` or `post_style`. The
//! style frame reaches the chain only through the hooks in
//! `scene_renderer/style_stages.rs`, and what the chain reads back is its
//! own (`post_targets::HdrStage`, a `PostTexture`).
//!
//! So a style package (#1915) can leave the kernel without the chain
//! following it, and the chain runs with no style at all. Comments, string
//! literals and `#[cfg(test)]` items aren't read: a test may well draw a
//! style through the chain.

#![allow(clippy::disallowed_methods)] // a test reads the crate's sources from disk

use std::path::Path;

/// The chain's files, from `src/`.
const CHAIN: &[&str] = &[
    "postprocess.rs",
    "post_targets.rs",
    "auto_exposure.rs",
    "scene_renderer/post_chain.rs",
];

/// The style frame's modules, which the chain may not path through.
const STYLE_MODULES: &[&str] = &[
    "stylize",
    "style_mask",
    "style_albedo",
    "entity_style",
    "post_style",
];

/// `text` with every comment, string and char literal blanked to spaces
/// (newlines kept, so lines still count), then every `#[cfg(test)]` item.
fn code_of(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = text[i..].find('\n').map_or(b.len(), |n| i + n);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = text[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                blank(&mut out, i, end);
                i = end;
            }
            b'r' if matches!(b.get(i + 1), Some(b'"' | b'#'))
                && !b
                    .get(i.wrapping_sub(1))
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_') =>
            {
                // A raw string: r"..." or r#"..."#
                let hashes = b[i + 1..].iter().take_while(|c| **c == b'#').count();
                if b.get(i + 1 + hashes) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let close = format!("\"{}", "#".repeat(hashes));
                let body = i + 2 + hashes;
                let end = text[body..]
                    .find(&close)
                    .map_or(b.len(), |n| body + n + close.len());
                blank(&mut out, i, end);
                i = end;
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let end = (j + 1).min(b.len());
                blank(&mut out, i, end);
                i = end;
            }
            b'\'' => {
                // A char literal ('a', '\n', '\''), else a lifetime
                if b.get(i + 1) == Some(&b'\\') {
                    let end = text[i + 2..].find('\'').map_or(b.len(), |n| i + 2 + n + 1);
                    blank(&mut out, i, end);
                    i = end;
                } else if let Some(c) = text[i + 1..].chars().next() {
                    let after = i + 1 + c.len_utf8();
                    if b.get(after) == Some(&b'\'') {
                        blank(&mut out, i, after + 1);
                        i = after + 1;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    let mut code = String::from_utf8(out).expect("blanking keeps UTF-8 boundaries");
    // Each `#[cfg(test)]` item, to its `;` or its braces' close
    while let Some(at) = code.find("#[cfg(test)]") {
        let rest = &code[at..];
        let (open, semi) = (rest.find('{'), rest.find(';'));
        let end = match (open, semi) {
            (Some(o), Some(s)) if s < o => at + s + 1,
            (Some(o), _) => {
                let mut depth = 0usize;
                let mut end = code.len();
                for (k, c) in code[at + o..].char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                end = at + o + k + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                end
            }
            (None, Some(s)) => at + s + 1,
            (None, None) => code.len(),
        };
        let kept: String = code[at..end]
            .chars()
            .map(|c| if c == '\n' { '\n' } else { ' ' })
            .collect();
        code.replace_range(at..end, &kept);
    }
    code
}

/// Each style name in `text`'s code, as `line: name`.
fn style_names(text: &str) -> Vec<String> {
    let code = code_of(text);
    let mut found = Vec::new();
    for (n, line) in code.lines().enumerate() {
        let idents = line
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty());
        for ident in idents {
            let style_type = ident
                .strip_prefix("Style")
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_uppercase());
            if style_type || STYLE_MODULES.contains(&ident) {
                found.push(format!("{}: {ident}", n + 1));
            }
        }
    }
    found
}

#[test]
fn the_post_chain_names_no_style_type() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = Vec::new();
    for file in CHAIN {
        let text =
            std::fs::read_to_string(src.join(file)).unwrap_or_else(|e| panic!("src/{file}: {e}"));
        assert!(text.len() > 1000, "src/{file} is nearly empty");
        found.extend(
            style_names(&text)
                .into_iter()
                .map(|f| format!("src/{file}:{f}")),
        );
    }
    assert!(
        found.is_empty(),
        "the post chain names the style frame; reach it through the hooks in \
         scene_renderer/style_stages.rs and read back a post_targets type \
         (#1912, ADR 0143):\n{}",
        found.join("\n")
    );
}

/// The scan finds a planted style type and a path through `stylize`, and
/// passes over the same names in a comment, a string, a char's neighbour
/// and a test module.
#[test]
fn a_planted_style_type_fails_the_scan() {
    let planted = r##"
pub struct PostProcessResources {
    pub styles: crate::stylize::StyleTargets,
}
// a comment naming StyleTargets and crate::stylize
/* a block naming StyleSet */
fn f<'a>(x: &'a str) -> char { let _ = "StyleFrame"; let _ = r#"stylize::StyleSet"#; 'S' }
fn g(mask: Option<&crate::style_mask::MaskDraw>) {}
#[cfg(test)]
mod tests {
    use crate::stylize::StyleSet;
}
"##;
    assert_eq!(
        style_names(planted),
        vec!["3: stylize", "3: StyleTargets", "8: style_mask"]
    );
    // Names that only start like one are the chain's own
    assert!(style_names("fn run(style_dt: f32, styles: u32, Styled: u8, Style: u8) {}").is_empty());
}
