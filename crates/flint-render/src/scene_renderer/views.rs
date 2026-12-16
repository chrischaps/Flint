//! Drawing the frame as several views (ADR 0120, ADR 0141 section 13): a
//! view composer's views, each the whole frame again. The composer is a
//! package's (`crate::view_composer`); comic panels are the one there is.
//!
//! Each view is drawn by [`SceneRenderer::encode_to`], with the view's
//! camera, into a picture of the view's size. What the frame keeps at its
//! size (the HDR chain and the style targets in `PostProcessResources`, the
//! MSAA targets, the scaled depth, the style mask's and
//! albedo's passes, the selection mask, each render feature's own) is a
//! [`ViewSlot`] each view holds its own of and swaps in around its draw, so
//! a style sees the view's size, depth and camera and keeps its history per
//! view, and nothing is remade from frame to frame.
//!
//! The frame's uniforms are written through the queue and land with the
//! next submission, so each view but the last is submitted on its own
//! encoder: N views are N submissions, and a frame of one view is still one.
//! The last view and the page go into the caller's encoder.

use super::SceneRenderer;
use crate::camera::Camera;
use crate::gpu_counts::CountedDevice;
use crate::postprocess::{PostProcessConfig, PostProcessResources};
use crate::view_composer::{ComposeCx, LayOutCx, Looks, ViewComposer, ViewSceneCx};
use std::any::Any;
use std::collections::HashMap;

/// What a view of the frame keeps at its own size: the renderer's fields
/// [`SceneRenderer::swap_view`] trades with a view's.
#[derive(Default)]
pub(crate) struct ViewSlot {
    postprocess_resources: Option<PostProcessResources>,
    msaa: super::msaa::MsaaView,
    scaled_depth: Option<std::sync::Arc<crate::render_scale::ScaledDepth>>,
    depth_upscale: Option<crate::render_scale::DepthUpscale>,
    surface_size: (u32, u32),
    style_passes: super::style_mask::StylePasses,
    /// The styles' own textures at this view's size (#1912: the style
    /// frame's, beside the chain's resources).
    style_targets: crate::stylize::StyleTargets,
    /// What the styles keep for this view (#1913): its frame count and
    /// each style's history, traded with the renderer's `StyleSet`.
    styles: crate::stylize::ViewStyles,
    selection_outline: Option<crate::selection_outline::SelectionOutline>,
    /// Each render feature's size-keyed state (ADR 0141 section 13), what
    /// its `new_view` made, by the renderer's feature order; `None` for a
    /// feature that keeps none.
    features: Vec<Option<Box<dyn Any + Send>>>,
}

/// One view's picture, its depth and its view of the frame.
struct ViewTarget {
    size: (u32, u32),
    format: wgpu::TextureFormat,
    msaa: u32,
    scale: f32,
    /// Its picture and depth, which a captured frame reads (#1085).
    color: wgpu::Texture,
    color_view: wgpu::TextureView,
    depth: wgpu::Texture,
    depth_view: wgpu::TextureView,
    /// What the composer's page reads of the picture
    picture: Box<dyn Any + Send>,
    slot: ViewSlot,
}

/// The renderer's views: the composer a host handed it, the scene's
/// `[post_process]` a view's look is laid over, and the views kept by name.
#[derive(Default)]
pub(crate) struct ViewState {
    composer: Option<Box<dyn ViewComposer>>,
    /// The scene's `[post_process]` as written, which a view's look is
    /// laid over
    base: Option<flint_scene::PostProcessDef>,
    /// Kept while the scene lasts, so a cut back to a layout is free
    targets: HashMap<String, ViewTarget>,
    /// How many submissions the last frame of views took (one a view)
    submissions: usize,
    /// The views the last frame drew, in order; empty for a frame drawn as
    /// one view. A capture exports these views' style history (#1938).
    drawn: Vec<String>,
    /// Style history a capture holds for a view by name (#1938), until the
    /// view is drawn: then it is the view's own, in its `ViewStyles`.
    pending_history: HashMap<String, Vec<crate::stylize::history::ImportedHistory>>,
}

impl ViewState {
    pub(crate) fn new(composer: Option<Box<dyn ViewComposer>>) -> Self {
        Self {
            composer,
            ..Default::default()
        }
    }

    /// Another composer (#1801), the views kept for the last one gone: each
    /// holds the last features' share of its frame too.
    pub(crate) fn set_composer(&mut self, composer: Option<Box<dyn ViewComposer>>) {
        self.composer = composer;
        self.targets.clear();
        self.drawn.clear();
    }

    pub(crate) fn has_composer(&self) -> bool {
        self.composer.is_some()
    }
}

impl SceneRenderer {
    /// A scene's load, for the view composer (#1739): the scene file's
    /// top-level `tables`, and its `[post_process]` as written (`base`),
    /// which a view's own look is laid over. It forgets the last scene's
    /// views. A host calls it where it sets the scene's post-processing;
    /// with no composer it only keeps `base`.
    pub fn bind_scene_views(
        &mut self,
        tables: &toml::Table,
        scene: &str,
        base: Option<&flint_scene::PostProcessDef>,
    ) {
        self.views.base = base.cloned();
        self.views.targets.clear();
        self.views.drawn.clear();
        let scope = self.asset_scope();
        let looks = Looks {
            base: self.views.base.as_ref(),
            scope: &scope,
            styles: &self.styles,
        };
        if let Some(composer) = self.views.composer.as_mut() {
            composer.bind_scene(&ViewSceneCx {
                tables,
                scene,
                looks: &looks,
            });
        }
    }

    /// The view composer, if it is a `T`.
    pub fn view_composer<T: ViewComposer>(&self) -> Option<&T> {
        let composer = self.views.composer.as_deref()?;
        (composer as &dyn Any).downcast_ref::<T>()
    }

    /// Change the view composer mid-scene (a script's cut), with the looks a
    /// view may be drawn under: `None` when it isn't a `T`. The views kept
    /// for each name stay, so cutting back to a layout draws at once.
    pub fn edit_views<T: ViewComposer, R>(
        &mut self,
        edit: impl FnOnce(&mut T, &Looks) -> R,
    ) -> Option<R> {
        let scope = self.asset_scope();
        let looks = Looks {
            base: self.views.base.as_ref(),
            scope: &scope,
            styles: &self.styles,
        };
        let composer = self.views.composer.as_deref_mut()?;
        let composer = (composer as &mut dyn Any).downcast_mut::<T>()?;
        Some(edit(composer, &looks))
    }

    /// Submissions the last frame of views took (one a view), for tests.
    pub fn view_submissions(&self) -> usize {
        self.views.submissions
    }

    /// Views kept, for tests: one a view name drawn this scene.
    pub fn views_kept(&self) -> usize {
        self.views.targets.len()
    }

    /// The frame, whatever its views: [`encode_to`](Self::encode_to) for
    /// one, else each view's camera into its picture and the composer's
    /// page laid over `target_view` (#880). `world` finds what a view
    /// follows; without it a following view looks from the world's origin.
    ///
    /// A frame of N views submits N - 1 of them itself (each view's
    /// uniforms must land before its draw), so the caller's encoder holds
    /// the last view, the page and whatever the caller adds; it submits
    /// that as always and calls [`frame_submitted`](Self::frame_submitted).
    #[allow(clippy::too_many_arguments)]
    pub fn encode_frame_to<'d>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        depth: impl Into<crate::bind_cache::DepthTarget<'d>>,
        camera: &Camera,
        target_view: &wgpu::TextureView,
        world: Option<&flint_ecs::FlintWorld>,
    ) {
        let Some(mut composer) = self.views.composer.take() else {
            self.views.drawn.clear();
            self.encode_to(device, queue, encoder, depth, camera, target_view);
            return;
        };
        let count = if self.device_lost {
            0
        } else {
            composer.lay_out(&LayOutCx {
                device,
                format: self.surface_format,
                frame_size: self.surface_size,
                pixels_per_point: self.pixels_per_point,
                camera,
                world,
            })
        };
        if count == 0 {
            self.views.drawn.clear();
            self.encode_to(device, queue, encoder, depth, camera, target_view);
        } else {
            self.encode_views(
                device,
                queue,
                encoder,
                camera,
                target_view,
                &mut *composer,
                count,
            );
        }
        self.views.composer = Some(composer);
    }

    /// [`encode_frame_to`](Self::encode_frame_to) with its own submission,
    /// as [`render_to`](Self::render_to) is `encode_to`'s.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame_to<'d>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        depth: impl Into<crate::bind_cache::DepthTarget<'d>>,
        camera: &Camera,
        target_view: &wgpu::TextureView,
        world: Option<&flint_ecs::FlintWorld>,
    ) {
        if self.device_lost {
            return;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Frame Encoder"),
        });
        self.encode_frame_to(
            device,
            queue,
            &mut encoder,
            depth,
            camera,
            target_view,
            world,
        );
        queue.submit(std::iter::once(encoder.finish()));
        self.frame_submitted();
    }

    /// The frame [`encode_frame_to`](Self::encode_frame_to) drew, once
    /// more, at `size` pixels into `target_view` (#2353: a player's picture
    /// larger than its window), as if the window were that size and its
    /// display `pixels_per_point`: styles sized in points (ASCII's cells)
    /// and world lines draw at that scale.
    ///
    /// Everything the frame keeps at its size is a [`ViewSlot`] of its own,
    /// made for this draw and dropped after it, as a comic panel's is made
    /// (the HDR chain, MSAA, the style targets and history, the selection
    /// mask, each render feature's), and the views' targets, the GPU timer,
    /// a description and a capture are held aside: the window's frames
    /// before and after are drawn as if this one never was. A style that
    /// keeps history and auto exposure start afresh (exposure settles at
    /// once, as on a scene's first frame).
    ///
    /// The frame's uniforms are written through the queue, so the caller
    /// submits `encoder` on its own, after the window's frame and before
    /// the next frame's `prepare`. It makes the slot's targets every call:
    /// for an occasional picture, never a frame a game draws every frame.
    #[allow(clippy::too_many_arguments)]
    pub fn encode_frame_at<'d>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        size: (u32, u32),
        pixels_per_point: f32,
        depth: impl Into<crate::bind_cache::DepthTarget<'d>>,
        camera: &Camera,
        target_view: &wgpu::TextureView,
        world: Option<&flint_ecs::FlintWorld>,
    ) {
        if self.device_lost || size.0 == 0 || size.1 == 0 {
            return;
        }
        let mut slot = ViewSlot {
            features: self.features.list.iter().map(|f| f.new_view()).collect(),
            ..Default::default()
        };
        self.swap_view(&mut slot);
        self.resize_postprocess(device, size.0, size.1);
        let window_points = (self.pixels_per_point, self.world_line_px_per_point);
        self.pixels_per_point = pixels_per_point;
        self.world_line_px_per_point = pixels_per_point;
        let targets = std::mem::take(&mut self.views.targets);
        let drawn = std::mem::take(&mut self.views.drawn);
        let submissions = self.views.submissions;
        let timer = self.gpu_timer.take();
        let log = self.frame_log.take();
        let taps = self.frame_taps.take();

        self.encode_frame_to(device, queue, encoder, depth, camera, target_view, world);

        self.frame_taps = taps;
        self.frame_log = log;
        self.gpu_timer = timer;
        self.views.submissions = submissions;
        self.views.drawn = drawn;
        // The picture's own views (a comic page's panels) go with its slot
        self.views.targets = targets;
        (self.pixels_per_point, self.world_line_px_per_point) = window_points;
        self.swap_view(&mut slot);
    }

    /// The `count` views `composer` laid out, each into its picture, then
    /// its page over `target_view`.
    #[allow(clippy::too_many_arguments)]
    fn encode_views(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        target_view: &wgpu::TextureView,
        composer: &mut dyn ViewComposer,
        count: usize,
    ) {
        let frame_size = self.surface_size;
        let format = self.surface_format;
        let msaa = self.pipelines.samples();
        let scale = self.render_scale;
        let mut targets = std::mem::take(&mut self.views.targets);
        let last = count - 1;
        let mut submissions = 0;
        // A described page names the camera its views' are made from (#1176)
        if let Some(log) = &mut self.frame_log {
            log.page_camera = Some(crate::frame_replay::CameraState::of(camera));
        }
        for i in 0..count {
            let view = composer.view(i);
            let size = view.size;
            let fits = targets.get(view.name).is_some_and(|v| {
                v.size == size && v.format == format && v.msaa == msaa && v.scale == scale
            });
            if !fits {
                let target = self.new_view_target(device, &*composer, size, format);
                targets.insert(view.name.to_string(), target);
            }
            let target = targets.get_mut(view.name).expect("made above");
            // A capture's history for this view becomes its own (#1938),
            // for its styles to take at this draw
            if let Some(histories) = self.views.pending_history.remove(view.name) {
                target.slot.styles.import_history(histories);
            }

            // The view's look in place of the frame's, under the same caps
            // and on the same boil
            let own = view.post.map(|config| {
                let mut config = crate::quality::mask_post_process(config, &self.quality);
                config.boil = self.postprocess_config.boil;
                config
            });
            let frame_config: Option<PostProcessConfig> =
                own.map(|c| std::mem::replace(&mut self.postprocess_config, c));
            self.swap_view(&mut target.slot);
            let depth = crate::bind_cache::DepthTarget::new(&target.depth_view);
            // A described frame names each view (#1084)
            if let Some(log) = &mut self.frame_log {
                log.panels.push(view.name.to_string());
            }
            // and a captured one reads the view's picture as its surface
            if let Some(taps) = &mut self.frame_taps {
                taps.view = crate::frame_taps::CaptureTargets {
                    surface: Some(target.color.clone()),
                    depth: Some(target.depth.clone()),
                };
            }
            if i == last {
                self.encode_to(
                    device,
                    queue,
                    encoder,
                    depth,
                    &view.camera,
                    &target.color_view,
                );
            } else {
                // Its uniforms land with this submission, before the next
                // view writes its own; the GPU timer's scopes are the last
                // view's, in the caller's encoder
                let mut own_encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("Panel Encoder"),
                    });
                let timer = self.gpu_timer.take();
                self.encode_to(
                    device,
                    queue,
                    &mut own_encoder,
                    depth,
                    &view.camera,
                    &target.color_view,
                );
                self.gpu_timer = timer;
                queue.submit(std::iter::once(own_encoder.finish()));
            }
            submissions += 1;
            self.swap_view(&mut target.slot);
            if let Some(config) = frame_config {
                self.postprocess_config = config;
            }
        }
        let names: Vec<String> = (0..count)
            .map(|i| composer.view(i).name.to_string())
            .collect();
        self.views.drawn.clone_from(&names);
        let pictures: Vec<&(dyn Any + Send)> =
            names.iter().map(|name| &*targets[name].picture).collect();
        composer.compose(
            &mut ComposeCx {
                queue,
                encoder,
                target: target_view,
                frame_size,
            },
            &pictures,
        );
        let page = composer.page_pass();
        if let Some(log) = &mut self.frame_log {
            log.on_page = true;
            let pass = log.ran(page, false);
            pass.writes(&["surface"]);
            pass.pass.also = names;
        }
        // The page, read from the host's own output (#1085)
        if let Some(mut taps) = self.frame_taps.take() {
            taps.view = taps.host().clone();
            let mut scopes = crate::frame_capture::FrameScopes {
                timer: None,
                log: self.frame_log.take(),
                taps: Some(taps),
                knobs: None,
            };
            self.tap_pass(device, &mut scopes, encoder, page);
            self.frame_log = scopes.log;
            self.frame_taps = scopes.taps;
        }
        self.views.targets = targets;
        self.views.submissions = submissions;
    }

    /// A view's picture, depth and view of the frame at `size`, the view's
    /// HDR chain built by the same [`resize_postprocess`](Self::resize_postprocess)
    /// the window's is.
    fn new_view_target(
        &mut self,
        device: &wgpu::Device,
        composer: &dyn ViewComposer,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> ViewTarget {
        let extent = wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        };
        let color = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Panel Picture"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Panel Depth"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                // Copied out by a frame capture (#1085)
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let picture = composer.picture(device, &color_view);
        let mut slot = ViewSlot {
            features: self.features.list.iter().map(|f| f.new_view()).collect(),
            ..Default::default()
        };
        self.swap_view(&mut slot);
        self.resize_postprocess(device, size.0, size.1);
        self.swap_view(&mut slot);
        ViewTarget {
            size,
            format,
            msaa: self.pipelines.samples(),
            scale: self.render_scale,
            color,
            color_view,
            depth,
            depth_view,
            picture,
            slot,
        }
    }

    /// Each style's history after the last frame (#1136), from every view
    /// it drew (#1938): the frame's own when it was one view, else each
    /// view's in the order drawn, swapped in to be asked and back.
    pub(crate) fn export_style_history(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> (
        Vec<crate::stylize::history::StyleHistoryState>,
        Vec<crate::stylize::history::StagedHistory>,
    ) {
        let set = &mut self.style_frame.set;
        if self.views.drawn.is_empty() {
            let frame = set.last_frame();
            return set.export_history(device, encoder, None, frame);
        }
        let (mut states, mut staged) = (Vec::new(), Vec::new());
        for name in &self.views.drawn {
            let Some(target) = self.views.targets.get_mut(name) else {
                continue;
            };
            set.swap_view(&mut target.slot.styles);
            let frame = set.last_frame();
            let (s, c) = set.export_history(device, encoder, Some(name), frame);
            set.swap_view(&mut target.slot.styles);
            states.extend(s);
            staged.extend(c);
        }
        (states, staged)
    }

    /// Keep a capture's history for the view it names (#1938) until that
    /// view's next draw.
    pub(crate) fn import_view_history(
        &mut self,
        view: String,
        history: crate::stylize::history::ImportedHistory,
    ) {
        let history = self.style_frame.set.noted(history);
        let kept = self.views.pending_history.entry(view).or_default();
        kept.retain(|h| h.state.style != history.state.style);
        kept.push(history);
    }

    /// A line for each view's history that no style has taken (#1938):
    /// a view not drawn since, or a style it doesn't draw.
    pub(crate) fn waiting_view_history(&self) -> Vec<String> {
        let mut said = Vec::new();
        let mut names: Vec<&String> = self.views.pending_history.keys().collect();
        names.sort();
        for view in names {
            for h in &self.views.pending_history[view] {
                said.push(format!(
                    "{view}: {}: the capture's history waits for a view the frame didn't draw",
                    h.state.style
                ));
            }
        }
        let mut names: Vec<&String> = self.views.targets.keys().collect();
        names.sort();
        for view in names {
            for style in self.views.targets[view].slot.styles.waiting_history() {
                said.push(format!(
                    "{view}: {style}: the capture's history waits for a style the view didn't draw"
                ));
            }
        }
        said
    }

    /// Trade the renderer's view of the frame for `slot`'s.
    fn swap_view(&mut self, slot: &mut ViewSlot) {
        use std::mem::swap;
        swap(
            &mut self.postprocess_resources,
            &mut slot.postprocess_resources,
        );
        self.msaa.swap_view(&mut slot.msaa);
        swap(&mut self.scaled_depth, &mut slot.scaled_depth);
        swap(&mut self.depth_upscale, &mut slot.depth_upscale);
        swap(&mut self.surface_size, &mut slot.surface_size);
        self.style_mask.swap_passes(&mut slot.style_passes);
        swap(&mut self.style_frame.targets, &mut slot.style_targets);
        self.style_frame.set.swap_view(&mut slot.styles);
        swap(&mut self.selection_outline, &mut slot.selection_outline);
        // Each feature trades its own (ADR 0141 section 13)
        for (feature, view) in self.features.list.iter_mut().zip(&mut slot.features) {
            if let Some(view) = view {
                feature.swap_view(view);
            }
        }
    }
}
