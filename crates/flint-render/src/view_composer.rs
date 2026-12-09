//! The view composer (ADR 0141 section 13, #1739): what a package registers
//! to draw the frame as several views of the scene laid on one page, without
//! the renderer naming it.
//!
//! A view isn't a place in the frame. Each one is the whole frame drawn
//! again by `SceneRenderer::encode_to`, with the view's camera and look, into
//! a picture of the view's size, and the renderer swaps a `ViewSlot` of
//! size-keyed state (the HDR chain, the style targets, MSAA, each feature's
//! `new_view`) in around each draw, so a style keeps its history per view
//! (ADR 0120). So the composer answers three questions and the renderer
//! does the drawing:
//!
//! | Asked | What | When |
//! |---|---|---|
//! | [`bind_scene`](ViewComposer::bind_scene) | a scene's load: its top-level tables, and the looks a view may be drawn under | `SceneRenderer::bind_scene_views` (the hosts call it where they set the scene's post-processing) |
//! | [`lay_out`](ViewComposer::lay_out) / [`view`](ViewComposer::view) | this frame's views: each one's name, size, camera and own look | each `encode_frame_to` |
//! | [`picture`](ViewComposer::picture) | what the page reads of a view's picture, made with it | a view made or remade |
//! | [`compose`](ViewComposer::compose) | the page: every view's picture laid over the frame | after the last view, over the frame |
//!
//! **At most one composer a renderer.** A package registers a maker
//! (`flint_package::Registry::view_composer`), and a host hands the made one
//! to [`RendererConfig::composer`](crate::RendererConfig::composer). With
//! none, or one that lays out no views, the frame is one view, drawn by
//! `encode_to` exactly as it always was. A host reaches the composer by type
//! ([`SceneRenderer::view_composer`](crate::SceneRenderer::view_composer),
//! [`edit_views`](crate::SceneRenderer::edit_views)); no host and no kernel
//! crate names it.
//!
//! The renderer keeps each view's picture and depth by its name while the
//! scene lasts, so a cut back to a layout draws at once, and each view but
//! the last submits on its own encoder: its uniforms must land before the
//! next view writes its own (ADR 0120).

use crate::camera::Camera;
use crate::feature::FeatureCx;
use crate::postprocess::PostProcessConfig;
use flint_ecs::FlintWorld;
use std::any::Any;

/// A package's views of the frame (ADR 0141 section 13). Every method is
/// required, as a [`RenderFeature`](crate::feature::RenderFeature)'s are.
pub trait ViewComposer: Any + Send {
    /// The package's name.
    fn name(&self) -> &'static str;

    /// The page's pass, as a described frame and a capture name it.
    fn page_pass(&self) -> &'static str;

    /// A scene's load: what it lays out from the scene's tables, replacing
    /// the last scene's. The renderer forgets the last scene's views first.
    fn bind_scene(&mut self, cx: &ViewSceneCx<'_>);

    /// This frame's views, laid out for the frame's size, camera and world:
    /// how many. `0` draws the frame as one view, as with no composer.
    fn lay_out(&mut self, cx: &LayOutCx<'_>) -> usize;

    /// View `index` of what [`lay_out`](Self::lay_out) laid out, in drawing
    /// order.
    fn view(&self, index: usize) -> View<'_>;

    /// What the page reads of one view's picture (its bind group), made with
    /// the picture and kept with it: handed back to
    /// [`compose`](Self::compose).
    fn picture(&self, device: &wgpu::Device, picture: &wgpu::TextureView) -> Box<dyn Any + Send>;

    /// Lay the views' pictures (what [`picture`](Self::picture) made, in
    /// the views' order) on the page, over the frame.
    fn compose(&mut self, cx: &mut ComposeCx<'_>, pictures: &[&(dyn Any + Send)]);
}

/// What makes a composer: the shape a package registers.
pub type MakeComposer = fn(&FeatureCx) -> Box<dyn ViewComposer>;

/// One view of the frame this frame.
pub struct View<'a> {
    /// What the renderer keeps its picture by.
    pub name: &'a str,
    /// Its picture's size in pixels, never 0.
    pub size: (u32, u32),
    /// The camera it draws with.
    pub camera: Camera,
    /// Its own look (from [`Looks::resolve`]), drawn under the renderer's
    /// quality caps and the frame's boil; `None` draws with the frame's.
    pub post: Option<&'a PostProcessConfig>,
}

/// What [`ViewComposer::bind_scene`] is lent.
pub struct ViewSceneCx<'a> {
    /// The scene file's top-level tables.
    pub tables: &'a toml::Table,
    /// The scene, for a warning's first word.
    pub scene: &'a str,
    /// The looks a view may be drawn under.
    pub looks: &'a Looks<'a>,
}

/// What [`ViewComposer::lay_out`] is lent.
pub struct LayOutCx<'a> {
    pub device: &'a wgpu::Device,
    /// The frame's format, which the page is drawn in.
    pub format: wgpu::TextureFormat,
    /// The frame's size in pixels.
    pub frame_size: (u32, u32),
    pub pixels_per_point: f32,
    /// The frame's camera, which a view's is made from.
    pub camera: &'a Camera,
    /// What a view follows; `None` for a host with no world at hand.
    pub world: Option<&'a FlintWorld>,
}

/// What [`ViewComposer::compose`] is lent.
pub struct ComposeCx<'a> {
    pub queue: &'a wgpu::Queue,
    pub encoder: &'a mut wgpu::CommandEncoder,
    /// The frame the page is drawn over.
    pub target: &'a wgpu::TextureView,
    pub frame_size: (u32, u32),
}

/// The looks a view may be drawn under: the scene's `[post_process]` as
/// written, with a look and keys laid over it, as `--look` lays one.
pub struct Looks<'a> {
    pub(crate) base: Option<&'a flint_scene::PostProcessDef>,
    pub(crate) scope: &'a flint_core::project::AssetScope,
    pub(crate) styles: &'a crate::stylize::StyleRegistry,
}

impl Looks<'_> {
    /// A view's own post-processing: the scene's `[post_process]` (with the
    /// look it names), the look `look` names laid over that, then `keys`.
    pub fn resolve(
        &self,
        look: Option<&str>,
        keys: Option<&toml::Table>,
    ) -> Result<PostProcessConfig, String> {
        let mut def = match self.base {
            Some(def) => crate::look::resolve_in(def, def.look.as_deref(), self.scope)?,
            None => flint_scene::PostProcessDef::from_authored(toml::Table::new())
                .map_err(|e| format!("[post_process]: {e}"))?,
        };
        if let Some(name) = look {
            def = crate::look::find_in(name, self.scope)?.apply(Some(&def))?;
        }
        if let Some(keys) = keys {
            def = crate::look::overlay(Some(&def), keys)?;
        }
        Ok(crate::postprocess::post_process_config_from_def(
            &def,
            self.styles,
        ))
    }
}
