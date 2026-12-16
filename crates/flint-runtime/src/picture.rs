//! A picture the player keeps (#2349): the names a script's
//! `save_screenshot` and the built-in `screenshot` action share with the
//! player that writes the file.
//!
//! A script names a picture, never a path, as it names a save slot: the
//! player decides the folder (its pictures folder under the game's id), so
//! a game can't write anywhere else on the player's machine.

/// The built-in action that saves a picture with the HUD in: F12 unless a
/// game's or the player's input config binds it otherwise (`bindings = []`
/// turns it off).
pub const SCREENSHOT_ACTION: &str = "screenshot";
/// The key [`SCREENSHOT_ACTION`] is on in the built-in input config.
pub const SCREENSHOT_KEY: &str = "F12";
/// The event scripts' `on_event` hear once a picture is written:
/// `#{ path, name, width, height }`.
pub const SCREENSHOT_SAVED: &str = "screenshot_saved";
/// The event scripts' `on_event` hear when a picture couldn't be written:
/// `#{ name, error }`.
pub const SCREENSHOT_FAILED: &str = "screenshot_failed";
/// The event scripts' `on_event` hear once a `capture_to_sprite` can be
/// drawn (#2354): `#{ name, width, height }`.
pub const SPRITE_CAPTURED: &str = "sprite_captured";
/// The event scripts' `on_event` hear when a `capture_to_sprite` couldn't
/// be taken: `#{ name, error }`.
pub const SPRITE_CAPTURE_FAILED: &str = "sprite_capture_failed";
/// The longest name a picture may be given, without `.png`.
pub const MAX_PICTURE_NAME: usize = 64;
/// `save_screenshot`'s `scale` (#2353): from the window's size...
pub const MIN_PICTURE_SCALE: f32 = 1.0;
/// ...to this many times it on each side. A 4K window's picture at 4 is
/// 15360x8640, its HDR chain a few GB: the player holds a side to the
/// device's largest texture, and memory is the game's to mind.
pub const MAX_PICTURE_SCALE: f32 = 4.0;

/// `name` as a picture's file name, without its `.png` (which may be given
/// or left off): 1 to 64 of letters, digits, `_`, `-` and spaces, starting
/// with a letter or a digit, and none of the names Windows keeps for
/// devices. No dot, so no folder can be reached and no other kind of file
/// written.
pub fn picture_name(name: &str) -> Result<String, String> {
    let given = name.trim();
    let stem = match given.len().checked_sub(4) {
        Some(at) if given.is_char_boundary(at) && given[at..].eq_ignore_ascii_case(".png") => {
            &given[..at]
        }
        _ => given,
    };
    let bad = |why: &str| Err(format!("'{name}' can't name a picture: {why}"));
    if stem.is_empty() {
        return bad("it is empty");
    }
    if stem.len() > MAX_PICTURE_NAME {
        return bad("it is longer than 64 characters");
    }
    if !stem
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' '))
    {
        return bad("a picture is named with letters, digits, _, - and spaces (the player picks its folder)");
    }
    if !stem.starts_with(|c: char| c.is_ascii_alphanumeric()) || stem.ends_with(' ') {
        return bad("it must start with a letter or a digit and not end with a space");
    }
    let lower = stem.to_ascii_lowercase();
    let device = |prefix: &str| {
        lower
            .strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && n != "0" && n.chars().all(|c| c.is_ascii_digit()))
    };
    if ["con", "prn", "aux", "nul"].contains(&lower.as_str()) || device("com") || device("lpt") {
        return bad("the name is reserved");
    }
    Ok(stem.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_named_plainly_and_png_is_optional() {
        assert_eq!(picture_name("skein").as_deref(), Ok("skein"));
        assert_eq!(picture_name("Skein.PNG").as_deref(), Ok("Skein"));
        assert_eq!(picture_name(" run 3 - won ").as_deref(), Ok("run 3 - won"));
        assert_eq!(
            picture_name(&"a".repeat(64)).as_deref(),
            Ok("a".repeat(64).as_str())
        );
        for bad in [
            "",
            ".png",
            "../skein",
            "C:\\skein",
            "a/b",
            "skein.jpg",
            "_x",
            "-x",
            "nul",
            "COM3",
            "lpt1.png",
            "trail .png",
            "ünïcode",
        ] {
            let err = picture_name(bad).unwrap_err();
            assert!(err.contains("can't name a picture"), "{bad}: {err}");
        }
        assert!(picture_name(&"a".repeat(65)).is_err());
        // com0 and com10 are no devices
        assert!(picture_name("com0").is_ok());
        assert!(picture_name("com10").is_ok());
    }
}
