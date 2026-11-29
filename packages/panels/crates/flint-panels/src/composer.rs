//! The panels' view composer (ADR 0141 section 13, #1739): a page's
//! layout, each panel's own look resolved, and what the renderer asks of
//! them each frame.

use crate::layout::{panel_camera, PanelCompositor, PanelLayout, PanelRect};
use flint_render::feature::FeatureCx;
use flint_render::view_composer::{ComposeCx, LayOutCx, Looks, View, ViewComposer, ViewSceneCx};
use flint_render::{Camera, PostProcessConfig};
use std::any::Any;

/// The frame laid out as a page of panels, or as one view with no layout.
#[derive(Default)]
pub struct PanelComposer {
    layout: Option<PanelLayout>,
    /// Each panel's own config, in the layout's order; `None` for a panel
    /// that draws with the frame's
    posts: Vec<Option<PostProcessConfig>>,
    compositor: Option<PanelCompositor>,
    /// This frame's rectangles and cameras, one a panel
    rects: Vec<PanelRect>,
    cameras: Vec<Camera>,
}

impl PanelComposer {
    /// The maker the package registers.
    pub fn make(_cx: &FeatureCx) -> Box<dyn ViewComposer> {
        Box::new(Self::default())
    }

    /// The layout the frame is drawn as, if it has panels.
    pub fn layout(&self) -> Option<&PanelLayout> {
        self.layout.as_ref()
    }

    /// Lay the frame out as `layout`'s panels, or as one view with `None`,
    /// each panel's `look` and `post_process` resolved through `looks` (a
    /// panel whose look doesn't resolve draws with the frame's, warned).
    pub fn set_layout(&mut self, layout: Option<PanelLayout>, looks: &Looks) {
        self.posts = layout.as_ref().map_or_else(Vec::new, |l| {
            l.panels
                .iter()
                .map(|spec| {
                    if !spec.has_own_look() {
                        return None;
                    }
                    match looks.resolve(spec.look.as_deref(), spec.post_process.as_ref()) {
                        Ok(config) => Some(config),
                        Err(e) => {
                            tracing::warn!(
                                "[panels.panel.{}]: {e} (drawn with the frame's look)",
                                spec.name
                            );
                            None
                        }
                    }
                })
                .collect()
        });
        self.layout = layout;
    }
}

/// A script's edit of the page (the `panels` module's calls, #880).
#[derive(Debug, Clone)]
pub enum PanelEdit {
    /// `set_panels(layout)`: a `[panels]` table in the scene's form.
    SetPanels { layout: toml::Table },
    /// `set_panel(name, keys)`: `keys` merged into one panel, made if new.
    SetPanel { name: String, keys: toml::Table },
    /// `remove_panel(name)`: one panel off the page.
    RemovePanel { name: String },
    /// `clear_panels()`: the frame as one view again.
    ClearPanels,
}

/// Lay `panel` on `renderer`'s composer, or warn naming `function` when
/// the edit doesn't parse. The views kept for each panel name stay, so
/// cutting back to a layout draws at once.
pub fn edit(renderer: &mut flint_render::SceneRenderer, function: &str, panel: &PanelEdit) {
    renderer.edit_views::<PanelComposer, _>(|composer, looks| {
        let edited = match (panel, composer.layout()) {
            (PanelEdit::SetPanels { layout }, _) => PanelLayout::parse(layout),
            (PanelEdit::SetPanel { name, keys }, Some(layout)) => {
                layout.with_panel(name, keys).map(Some)
            }
            (PanelEdit::SetPanel { name, keys }, None) => {
                let mut table = toml::Table::new();
                crate::layout::merge_panel(&mut table, name, keys);
                PanelLayout::parse(&table)
            }
            (PanelEdit::RemovePanel { name }, Some(layout)) => layout.without_panel(name),
            (PanelEdit::RemovePanel { .. }, None) | (PanelEdit::ClearPanels, _) => Ok(None),
        };
        match edited {
            Ok(layout) => composer.set_layout(layout, looks),
            Err(e) => tracing::warn!(target: "script", "{function}: [panels] {e}"),
        }
    });
}

impl ViewComposer for PanelComposer {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn page_pass(&self) -> &'static str {
        crate::PAGE_PASS
    }

    /// The scene's `[panels]`, or one view, replacing the last scene's.
    fn bind_scene(&mut self, cx: &ViewSceneCx<'_>) {
        let layout = PanelLayout::from_scene_tables(cx.tables, cx.scene);
        self.set_layout(layout, cx.looks);
    }

    fn lay_out(&mut self, cx: &LayOutCx<'_>) -> usize {
        let Some(layout) = &self.layout else {
            return 0;
        };
        let (width, height) = cx.frame_size;
        self.rects = layout.rects(width, height, cx.pixels_per_point);
        self.compositor = match self.compositor.take() {
            Some(c) if c.format() == cx.format => Some(c),
            _ => Some(PanelCompositor::new(cx.device, cx.format)),
        };
        self.cameras.clear();
        for (spec, rect) in layout.panels.iter().zip(&self.rects) {
            let size = rect.size();
            let followed = spec.follow.as_deref().and_then(|name| {
                let world = cx.world?;
                let found = world
                    .get_id(name)
                    .and_then(|id| world.get_world_position(id));
                if found.is_none() {
                    tracing::warn!(
                        "[panels.panel.{}] follow = \"{name}\": no such entity",
                        spec.name
                    );
                }
                found
            });
            self.cameras.push(panel_camera(
                spec,
                cx.camera,
                followed,
                size.0 as f32 / size.1 as f32,
            ));
        }
        self.cameras.len()
    }

    fn view(&self, index: usize) -> View<'_> {
        let layout = self.layout.as_ref().expect("laid out");
        View {
            name: &layout.panels[index].name,
            size: self.rects[index].size(),
            camera: self.cameras[index].clone(),
            post: self.posts.get(index).and_then(Option::as_ref),
        }
    }

    fn picture(&self, device: &wgpu::Device, picture: &wgpu::TextureView) -> Box<dyn Any + Send> {
        let compositor = self.compositor.as_ref().expect("made at lay_out");
        Box::new(compositor.picture_bind(device, picture))
    }

    fn compose(&mut self, cx: &mut ComposeCx<'_>, pictures: &[&(dyn Any + Send)]) {
        let (Some(layout), Some(compositor)) = (&self.layout, &self.compositor) else {
            return;
        };
        let panels: Vec<(PanelRect, &wgpu::BindGroup)> = self
            .rects
            .iter()
            .zip(pictures)
            .filter_map(|(rect, picture)| Some((*rect, picture.downcast_ref::<wgpu::BindGroup>()?)))
            .collect();
        compositor.encode(
            cx.queue,
            cx.encoder,
            cx.target,
            cx.frame_size,
            layout,
            &panels,
        );
    }
}
