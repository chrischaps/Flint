//! The invert package (#1915, epic #1909, ADR 0143): the invert style, the
//! first of the built-in style families to leave the kernel.
//!
//! The style ([`STYLE`]) is a value the kernel's style frame draws: a
//! descriptor and a pass, built through the frame's kit over its public
//! WGSL prelude, with no render feature and no subsystem (ADR 0143
//! decision 5). The `player` part registers it on the Package API
//! (`Registry::style`); every host puts the package list's styles under
//! its base style registry before a scene binds, so `--style invert`,
//! `[post_process.styles.invert]` and F4's Styles rows find it as they did
//! when it was built in.

mod style;

pub use style::{shader, ORDER, PACKAGE_NAME, STYLE};

#[cfg(feature = "player")]
pub mod player;

#[cfg(test)]
mod tests {
    /// The composed shader is the bytes the built-in's
    /// `wgsl!("prelude_core.wgsl", "invert.wgsl")` made, named so hot
    /// reload reads the package's own file from its folder, and naga takes
    /// it.
    #[test]
    fn the_shader_is_the_prelude_and_its_own_file() {
        let wgsl = super::shader();
        let own = include_str!("invert.wgsl");
        assert_eq!(
            wgsl.text,
            format!("{}{own}", flint_render::stylize::prelude::CORE.text)
        );
        assert_eq!(wgsl.files, ["prelude_core.wgsl", "invert:invert.wgsl"]);
        let module = naga::front::wgsl::parse_str(wgsl.text).expect("parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::default(),
        )
        .validate(&module)
        .expect("validates");
    }

    /// It keeps the chain place it had as a built-in, and the name its
    /// scenes' tables use.
    #[test]
    fn it_keeps_its_name_and_its_place() {
        assert_eq!(super::STYLE.name, "invert");
        assert_eq!(super::STYLE.default_order, Some(6.0));
        assert_eq!(super::STYLE.params.len(), 1);
    }
}
