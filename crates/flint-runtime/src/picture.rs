//! The name of a picture a game keeps for its player (#2349): a script
//! names a file, never a path, and the host decides the folder.

/// The longest name a picture may be given, in bytes.
pub const MAX_PICTURE_NAME: usize = 96;

/// `name` as a PNG's file name in the player's pictures folder: a plain
/// name (no folders, no leading dot, nothing a file system refuses, none of
/// Windows' device names), `.png` added when it has no extension. Why it
/// can't be one otherwise.
pub fn picture_file_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("an empty file name".into());
    }
    if name.len() > MAX_PICTURE_NAME {
        return Err(format!(
            "`{name}`: a file name of at most {MAX_PICTURE_NAME} bytes"
        ));
    }
    let refused = |c: char| {
        matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
    };
    if name.starts_with('.') || name.ends_with(['.', ' ']) || name.chars().any(refused) {
        return Err(format!(
            "`{name}`: a plain file name, written in the player's pictures folder (no folders, no leading dot)"
        ));
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, Some(extension)),
        None => (name, None),
    };
    let first = stem.split('.').next().unwrap_or_default().to_lowercase();
    let device = ["con", "prn", "aux", "nul"].contains(&first.as_str())
        || (first.len() == 4
            && (first.starts_with("com") || first.starts_with("lpt"))
            && first.ends_with(|c: char| c.is_ascii_digit()));
    if device {
        return Err(format!("`{name}`: the name is reserved"));
    }
    match extension {
        None => Ok(format!("{name}.png")),
        Some(e) if e.eq_ignore_ascii_case("png") => Ok(name.to_string()),
        Some(e) => Err(format!("`{name}`: a screenshot is a PNG, not .{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_a_plain_png_name() {
        assert_eq!(picture_file_name("skein").unwrap(), "skein.png");
        assert_eq!(
            picture_file_name(" Last Sortie.PNG ").unwrap(),
            "Last Sortie.PNG"
        );
        assert_eq!(
            picture_file_name("run 3.final").unwrap_err(),
            "`run 3.final`: a screenshot is a PNG, not .final"
        );
        for bad in [
            "",
            "  ",
            "../skein",
            "shots/skein",
            "C:skein",
            ".hidden",
            "a\\b",
            "skein.",
            "nul",
            "COM1.png",
            "a\tb",
        ] {
            assert!(picture_file_name(bad).is_err(), "{bad:?}");
        }
        assert!(picture_file_name(&"x".repeat(MAX_PICTURE_NAME + 1)).is_err());
    }
}
