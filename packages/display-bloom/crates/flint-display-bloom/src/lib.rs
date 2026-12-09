//! The display-bloom package (#1966, epic #1909, ADR 0143): the display
//! bloom style, a bloom over the displayed picture that spreads across
//! ASCII's glyph cells. The fifth of the built-in style families to leave
//! the kernel, and the first that keeps a chain of targets at sizes of its
//! own (`StyleFrame::target_sized`).
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude, with no render feature and no subsystem (ADR 0143
//! decision 5). The `player` part registers it on the Package API
//! (`Registry::style`); every host puts the package list's styles under
//! its base style registry before a scene binds, so `--style
//! display_bloom`, `[post_process.styles.display_bloom]` and F4's Styles
//! rows find it as they did when it was built in. The style is
//! `display_bloom` (a style's name is an identifier); only `[packages]`
//! says `display-bloom`.

mod style;

pub use style::{level_count, shader, MAX_LEVELS, ORDER, PACKAGE_NAME, STYLE};

#[cfg(feature = "player")]
pub mod player;
