//! The debug HUD's seam (#1559): what the player asks of the debug-hud
//! package, which makes the engine's F3/F4 panels, lays them out, drives F3
//! and F4, paints the error cards and draws F2's frame-time graph.
//!
//! A launcher that lists the package registers one [`DebugHud`] maker
//! ([`Registry::debug_hud`](crate::Registry::debug_hud)). The player makes
//! it once a run and puts the run's [`DebugPanels`] in its resources at the
//! same time; with no maker there are neither, every panel a subsystem
//! would add has nowhere to go, and F3, F4 and the graph are not offered.
//!
//! | Moment | Hook | What the player lends |
//! |---|---|---|
//! | a scene's panels, after its renderer share | [`DebugHud::scene_panels`] | [`HudScene`]: the world, its authored styles, looks, schemas, the packages' panels |
//! | a look changed (#356) | [`DebugHud::look_changed`] | the authored styles under it, its name |
//! | once a frame, before the renderer prepares | [`DebugHud::sync`] | [`PanelCtx`]: world, renderer, device, camera, the run's resources, the panels' answers |
//! | the script's world lines are in | [`DebugHud::world_lines`] | the world and the camera, the frame's lines |
//! | F3, F4 | [`DebugHud::toggle`] | which |
//! | the HUD pass | [`DebugHud::ui`], [`DebugHud::cards`], [`DebugHud::graph`] | egui, the panels, a drawer for the player's own panels |
//!
//! What the hooks read of the player is named here, field by field: the
//! frame history and the hitch detector stay the player's, which hands the
//! graph its frames as [`GraphFrame`]s and its counters as
//! [`HitchCounters`], kernel types.

use crate::panels::{DebugPanel, DebugPanels, PanelCtx};
// A panel draws its own world lines since #1837, so the view they are drawn
// from is the panels' vocabulary; here at its old path
pub use crate::panels::WorldView;
use flint_core::world_line::WorldLine;
use flint_ecs::FlintWorld;
use flint_render::stylize::{StyleRegistry, StyleSettings};

/// Makes the run's debug HUD: what the debug-hud package registers.
pub type MakeHud = fn() -> Box<dyn DebugHud>;

/// The debug HUD a package brings. Its state is its own (a widget's mesh,
/// what it remembers between frames); the panels are the run's
/// [`DebugPanels`], lent to each hook, since subsystems add theirs too.
pub trait DebugHud: Send {
    /// A scene came up: the last scene's panels go (those that don't
    /// [outlive a scene](DebugPanel::outlives_scene)), this one's are made.
    fn scene_panels(&mut self, panels: &mut DebugPanels, scene: HudScene);

    /// The look changed (#356): F4 shows it as the one in use, and the
    /// style editors' Authored button and markers follow the scene's keys
    /// under it.
    fn look_changed(
        &mut self,
        panels: &mut DebugPanels,
        authored: &StyleSettings,
        current: Option<&str>,
    );

    /// Once a frame, before the renderer prepares: every panel applies its
    /// edits and reads back what it shows (#744). What the panels tell the
    /// player comes back in `ctx.host`.
    fn sync(&mut self, panels: &mut DebugPanels, ctx: &mut PanelCtx);

    /// F3 or F4 was pressed: `Some(open)` for whether the panels it toggled
    /// are open now, `None` when it had none to toggle.
    fn toggle(&mut self, panels: &mut DebugPanels, which: Toggle) -> Option<bool>;

    /// Lines the panels draw in the world this frame, added to `out`: each
    /// panel's own [`DebugPanel::world_lines`] (#1837; the ocean package's
    /// parity probe, #749).
    fn world_lines(&mut self, panels: &mut DebugPanels, view: &WorldView, out: &mut Vec<WorldLine>);

    /// The HUD pass's panels: what each paints in the world, then the open
    /// ones in their columns and strips, above everything a game draws.
    /// Returns the width the columns take at the right edge.
    fn ui(&mut self, ui: HudUi) -> f32;

    /// The cards in the bottom corner: the scripts that fail (#693), the
    /// styles that don't compile or load (#275), what a style's cap left
    /// out (#1246).
    fn cards(&mut self, ctx: &egui::Context, cards: &Cards);

    /// F2's frame-time graph (#1078) and its counters.
    fn graph(&mut self, ui: &mut egui::Ui, graph: &GraphView);
}

/// The lowest the debug panels' opacity goes (#2300): below it a column
/// over a bright scene loses its edges, and the slider that brings it back
/// is hard to find.
pub const PANEL_OPACITY_FLOOR: f32 = 0.2;

/// Where the opacity lives: egui's temp data, one value for the context,
/// so F2's overlay (the player's) and F3/F4's columns (the HUD's) read
/// the same one, and closing a panel keeps it.
fn panel_opacity_id() -> egui::Id {
    egui::Id::new("flint_debug_panel_opacity")
}

/// How opaque the debug panels' backgrounds are (#2300): from
/// [`PANEL_OPACITY_FLOOR`] to 1, 1 until something sets it. Only the fill
/// follows it; text and widgets keep their own colours, so they read at
/// every setting.
pub fn panel_opacity(ctx: &egui::Context) -> f32 {
    ctx.data(|d| d.get_temp::<f32>(panel_opacity_id()))
        .unwrap_or(1.0)
        .clamp(PANEL_OPACITY_FLOOR, 1.0)
}

/// Set the debug panels' opacity (the slider at the head of the columns,
/// the player's saved setting), held to [`PANEL_OPACITY_FLOOR`]..=1.
/// Returns the value kept.
pub fn set_panel_opacity(ctx: &egui::Context, opacity: f32) -> f32 {
    let kept = if opacity.is_finite() {
        opacity.clamp(PANEL_OPACITY_FLOOR, 1.0)
    } else {
        1.0
    };
    ctx.data_mut(|d| d.insert_temp(panel_opacity_id(), kept));
    kept
}

/// A panel's fill at `opacity`: its alpha scaled, in display space as egui
/// blends (premultiplied, so the colour scales with it).
pub fn panel_fill(fill: egui::Color32, opacity: f32) -> egui::Color32 {
    fill.gamma_multiply(opacity.clamp(0.0, 1.0))
}

/// The grey panel labels are drawn in, lifted toward this as the fill
/// thins.
const SEE_THROUGH_TEXT: egui::Color32 = egui::Color32::from_gray(240);

/// Text over a panel at `opacity` (#2300): egui's grey labels lifted toward
/// white as the fill thins, all the way at [`PANEL_OPACITY_FLOOR`], so they
/// hold out against a bright scene behind. Opaque panels are unchanged.
/// Colours a panel picks itself (a value's green, an alert's amber) stay.
pub fn see_through_text(visuals: &mut egui::Visuals, opacity: f32) {
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
    ] {
        widget.fg_stroke.color = see_through(widget.fg_stroke.color, opacity);
    }
}

/// A grey a panel draws text in, at `opacity`: lifted toward white as the
/// fill thins, as [`see_through_text`] lifts egui's own. Leave a colour
/// that says something (green, amber) as it is.
pub fn see_through(grey: egui::Color32, opacity: f32) -> egui::Color32 {
    let t = ((1.0 - opacity) / (1.0 - PANEL_OPACITY_FLOOR)).clamp(0.0, 1.0);
    if t <= 0.0 {
        return grey;
    }
    grey.lerp_to_gamma(SEE_THROUGH_TEXT, t)
}

/// The two panel keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    /// F3: the scene's panels (and the game's), not Rendering & Effects.
    Scene,
    /// F4: Rendering & Effects (ADR 0053).
    Render,
}

/// What [`DebugHud::scene_panels`] is lent: the scene as the player brought
/// it up.
pub struct HudScene<'a> {
    pub world: &'a FlintWorld,
    pub scene_path: &'a str,
    /// The style settings the scene authors (its `[post_process.styles]`),
    /// for the style editors' Authored button and markers (#268).
    pub authored: StyleSettings,
    /// Where the style editors find palettes and glyph sets (#322).
    pub assets: flint_core::project::AssetScope,
    /// The looks the scene's project offers, and the one in use.
    pub looks: Vec<flint_render::look::Look>,
    pub current_look: Option<&'a str>,
    /// The file Commit to scene writes (#364); `None` for a bundle's scene
    /// or the web's.
    pub scene_file: Option<std::path::PathBuf>,
    /// The schemas the scene was read with: a component whose schema puts
    /// fields on a panel gets one (#744).
    pub schemas: &'a flint_schema::SchemaRegistry,
    /// The packages' panels for this scene (`ScenePanels`, #1558), made by
    /// the player in registration order, for the HUD to place.
    pub packages: Vec<Box<dyn DebugPanel>>,
}

/// What [`DebugHud::ui`] is lent.
pub struct HudUi<'a> {
    pub ctx: &'a egui::Context,
    pub panels: &'a mut DebugPanels,
    pub view_proj: [[f32; 4]; 4],
    /// Draws one panel's contents: the player draws its own (a game's,
    /// through the extension that named it) and hands the rest to
    /// [`DebugPanel::ui`].
    pub draw: &'a mut dyn FnMut(&mut dyn DebugPanel, &mut egui::Ui),
}

/// What the corner cards show.
pub struct Cards<'a> {
    pub script_errors: &'a flint_script::ScriptErrors,
    /// The styles the scene draws with: their errors, and the registry the
    /// card's "doesn't load" names (#742).
    pub styles: &'a StyleRegistry,
    /// Points kept clear at the bottom (the web page's wordmark).
    pub inset: f32,
}

/// F2's graph this frame: its frames and counters, from the player's
/// history and hitch detector, and where it goes.
pub struct GraphView<'a> {
    pub frames: &'a [GraphFrame],
    pub counters: HitchCounters<'a>,
    pub layout: GraphLayout,
    /// The full overlay's form (the legend), or the compact one.
    pub full: bool,
}

/// The bands a bar is split into, bottom up. A host maps its own phases
/// onto these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    /// Scripts' callbacks, and the script UI
    Scripts,
    /// The fixed-step physics
    Physics,
    /// Everything else of the host's own work: input, animation, effects
    Other,
    /// Syncing the renderer with the world, drawing and submitting
    Render,
    /// The HUD pass, and handing the frame to the swapchain (the wait for
    /// the display under vsync)
    HudPresent,
    /// The frame's time that no phase accounts for: the OS, the driver,
    /// the compositor
    Elsewhere,
}

/// How many bands a frame has.
pub const BANDS: usize = Band::ALL.len();

impl Band {
    pub const ALL: [Band; 6] = [
        Band::Scripts,
        Band::Physics,
        Band::Other,
        Band::Render,
        Band::HudPresent,
        Band::Elsewhere,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Band::Scripts => "scripts",
            Band::Physics => "physics",
            Band::Other => "other",
            Band::Render => "render",
            Band::HudPresent => "hud/present",
            Band::Elsewhere => "elsewhere",
        }
    }

    /// The band's colour, from Okabe and Ito's palette (2008), which stays
    /// apart under the common colour-vision deficiencies. Vermillion is
    /// kept for the hitch mark alone.
    pub fn color(self) -> egui::Color32 {
        use egui::Color32;
        match self {
            Band::Scripts => Color32::from_rgb(230, 159, 0), // orange
            Band::Physics => Color32::from_rgb(0, 158, 115), // bluish green
            Band::Other => Color32::from_rgb(240, 228, 66),  // yellow
            Band::Render => Color32::from_rgb(86, 180, 233), // sky blue
            Band::HudPresent => Color32::from_rgb(204, 121, 167), // reddish purple
            Band::Elsewhere => Color32::from_gray(150),
        }
    }
}

/// One frame, as the graph draws it. Times are ms unless named.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GraphFrame {
    /// When it began, seconds (any epoch, the same for every frame).
    pub at: f64,
    /// Its wall time: how much of the graph's width it takes.
    pub wall_ms: f32,
    /// The bar's height: how long it stood on screen (under vsync pacing,
    /// whole refreshes; else the wall time).
    pub ms: f32,
    /// Its time in each band, indexed as [`Band::ALL`], stacked bottom
    /// up. What runs past `ms` is cut off at the top of the bar.
    pub bands: [f32; BANDS],
    /// The frame was a hitch: it gets a mark.
    pub hitch: bool,
}

impl GraphFrame {
    /// When it ended, seconds.
    pub fn end(&self) -> f64 {
        self.at + self.wall_ms as f64 / 1000.0
    }
}

/// How the graph is laid out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphLayout {
    /// The graph's size, points.
    pub size: egui::Vec2,
    /// The seconds its width spans, up to the newest frame's end.
    pub window_secs: f32,
    /// The display's refresh period, ms: the budget line, and twice it.
    pub budget_ms: f32,
    /// Label the budget lines in ms and fps (the compact form leaves the
    /// fps off).
    pub fps_labels: bool,
}

// What the counters under a graph say. Times are ms unless named.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HitchCounters<'a> {
    /// Hitches since the run began
    pub hitches: u64,
    /// Hitches a minute, over the run
    pub per_minute: f64,
    /// The worst frame judged
    pub worst_ms: f32,
    /// Seconds since the last hitch ended, if there was one
    pub since_last_secs: Option<f64>,
    /// The last hitch in one line: how long and whose time it was
    pub last: Option<&'a str>,
    /// Hitches of scene loads drawn behind a fade, counted apart from
    /// `hitches` (flint-player's `loading`, #1125); shown when there are any
    pub loading: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_opacity_is_one_value_held_to_its_floor() {
        let ctx = egui::Context::default();
        assert_eq!(panel_opacity(&ctx), 1.0, "opaque until set");
        assert_eq!(set_panel_opacity(&ctx, 0.5), 0.5);
        assert_eq!(panel_opacity(&ctx), 0.5);
        assert_eq!(set_panel_opacity(&ctx, 0.01), PANEL_OPACITY_FLOOR);
        assert_eq!(panel_opacity(&ctx), PANEL_OPACITY_FLOOR);
        assert_eq!(set_panel_opacity(&ctx, 3.0), 1.0);
        assert_eq!(set_panel_opacity(&ctx, f32::NAN), 1.0);
    }

    #[test]
    fn a_fill_at_an_opacity_scales_its_alpha() {
        let fill = egui::Color32::from_gray(27);
        assert_eq!(panel_fill(fill, 1.0), fill);
        let half = panel_fill(fill, 0.5);
        assert_eq!(half.a(), 128);
        assert_eq!(panel_fill(fill, 0.0).a(), 0);
    }

    #[test]
    fn labels_lift_toward_white_as_the_fill_thins() {
        let label = |opacity| {
            let mut visuals = egui::Visuals::dark();
            see_through_text(&mut visuals, opacity);
            visuals.widgets.noninteractive.fg_stroke.color
        };
        let dark = egui::Visuals::dark().widgets.noninteractive.fg_stroke.color;
        assert_eq!(label(1.0), dark, "an opaque panel is egui's own");
        let half = label(0.6);
        assert!(half.r() > dark.r() && half.r() < SEE_THROUGH_TEXT.r());
        assert_eq!(label(PANEL_OPACITY_FLOOR), SEE_THROUGH_TEXT);
    }
}
