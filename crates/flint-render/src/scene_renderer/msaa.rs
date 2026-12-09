//! The MSAA targets (ADR 0058) and the depth resolve, owned by
//! [`MsaaTargets`] (ADR 0118, #736).
//!
//! With 4x on, the scene passes draw into a multisampled colour and depth
//! pair and resolve colour into the HDR buffer. Depth is resolved by hand:
//! a fullscreen pass copies sample 0 into the caller's single-sample depth
//! view after each opaque phase, so every depth consumer (SSAO, DoF, fog,
//! volumetric, the ocean's grab) stays single-sample and unchanged.
//!
//! Colour is resolved by the render pass itself everywhere but DX12, where
//! a fullscreen pass of its own does it after each scene pass (#1941,
//! [`MsaaResolve`]): DX12's resolve of the `Rgba16Float` target gave a
//! pixel whose samples differ one half-float step or the next from frame
//! to frame on one binary and one GPU, so no DX12 4x frame was the same
//! twice.

use crate::gpu_counts::CountedDevice;
use crate::postprocess::HDR_FORMAT;
use crate::TrustedShader;

/// How the scene's 4x colour reaches the HDR buffer (#1941).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsaaResolve {
    /// The render pass's own resolve (`resolve_target`), which a tiling
    /// GPU does on chip.
    Hardware,
    /// A fullscreen pass that sums the four samples in one fixed order in
    /// f32 (`color_resolve.wgsl`), after each scene pass.
    Shader,
}

impl MsaaResolve {
    /// The resolve a backend draws with: [`Shader`](Self::Shader) on DX12,
    /// whose own resolve of a half-float target isn't the same twice (an
    /// RTX 4070 and an RTX 5070 Laptop, 2026-12-09); the render pass's
    /// everywhere else, so Vulkan, Metal and the web draw what they drew.
    pub fn for_backend(backend: wgpu::Backend) -> Self {
        match backend {
            wgpu::Backend::Dx12 => Self::Shader,
            _ => Self::Hardware,
        }
    }
}

/// The renderer's MSAA state: the targets at the frame's size, and the
/// depth (and, by shader, colour) resolve's pipeline, made the first frame
/// that draws 4x.
pub(crate) struct MsaaTargets {
    /// The targets at one view's size; each comic panel holds its own
    /// (`views::ViewSlot`) and swaps it in around its draw.
    view: MsaaView,
    resolve: Option<DepthResolve>,
    /// How colour is resolved, from the device's backend.
    color_resolve: MsaaResolve,
    /// The colour resolve's pipeline, made the first 4x frame resolving by
    /// shader.
    color_pipeline: Option<ColorResolve>,
}

/// The multisampled colour and depth at one size.
#[derive(Default)]
pub(crate) struct MsaaView {
    color: Option<MsaaColor>,
    /// The style mask keeps a bind group over its view, made again when
    /// this is (#306; by the view's identity since #960).
    depth: Option<(wgpu::Texture, wgpu::TextureView)>,
}

/// The multisampled colour target at one size, and, resolving by shader,
/// the colour resolve's bind group over it (made with it, so a frame makes
/// none).
struct MsaaColor {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    /// Made `TEXTURE_BINDING`, as the shader resolve reads it.
    bindable: bool,
    resolve_bind: Option<wgpu::BindGroup>,
}

/// The sample-0 depth resolve's pipeline and its bind group layout.
struct DepthResolve {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

/// The colour resolve's pipeline and its bind group layout (#1941).
struct ColorResolve {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl MsaaTargets {
    /// No targets yet, resolving colour as `device`'s backend wants.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            view: MsaaView::default(),
            resolve: None,
            color_resolve: MsaaResolve::for_backend(device.adapter_info().backend),
            color_pipeline: None,
        }
    }

    /// How colour is resolved.
    pub(crate) fn color_resolve(&self) -> MsaaResolve {
        self.color_resolve
    }

    /// Resolve colour by `how` from the next frame (the targets are made
    /// again if the shader needs to read them and they weren't made so).
    pub(crate) fn set_color_resolve(&mut self, how: MsaaResolve) {
        self.color_resolve = how;
    }

    /// What a scene pass resolves into: `hdr` while the render pass
    /// resolves, nothing while [`resolve_color_into`](Self::resolve_color_into)
    /// does.
    pub(crate) fn resolve_target<'a>(
        &self,
        hdr: &'a wgpu::TextureView,
    ) -> Option<&'a wgpu::TextureView> {
        (self.color_resolve == MsaaResolve::Hardware).then_some(hdr)
    }

    /// The multisampled colour and depth, bytes, every sample (#1091).
    pub(crate) fn bytes(&self) -> u64 {
        use crate::gpu_counts::bytes_of;
        self.view.color.as_ref().map_or(0, |c| bytes_of(&c.texture))
            + self.view.depth.as_ref().map_or(0, |d| bytes_of(&d.0))
    }

    /// Make what a 4x frame of `width` x `height` draws into, if it isn't
    /// made at that size yet: the targets at `samples`, and the resolves.
    pub(crate) fn prepare(&mut self, device: &wgpu::Device, samples: u32, width: u32, height: u32) {
        self.ensure_resolve_pipeline(device);
        if self.color_resolve == MsaaResolve::Shader {
            self.ensure_color_pipeline(device);
        }
        self.ensure_targets(device, samples, width, height);
    }

    /// Drop the targets, so the next frame makes them at a new sample
    /// count (`set_msaa`). The resolve pipeline is single-sample and kept.
    pub(crate) fn drop_targets(&mut self) {
        self.view.color = None;
        self.view.depth = None;
    }

    /// Trade this view's targets for a panel's (`views::ViewSlot`).
    pub(crate) fn swap_view(&mut self, other: &mut MsaaView) {
        std::mem::swap(&mut self.view, other);
    }

    /// The multisampled colour and depth textures, for a frame's
    /// description (#1084).
    pub(crate) fn textures(&self) -> (Option<&wgpu::Texture>, Option<&wgpu::Texture>) {
        (
            self.view.color.as_ref().map(|c| &c.texture),
            self.view.depth.as_ref().map(|(t, _)| t),
        )
    }

    /// The multisampled colour target. Made by [`Self::prepare`].
    pub(crate) fn color_view(&self) -> Option<&wgpu::TextureView> {
        self.view.color.as_ref().map(|c| &c.view)
    }

    /// The multisampled depth target. Made by [`Self::prepare`].
    pub(crate) fn depth_view(&self) -> Option<&wgpu::TextureView> {
        self.view.depth.as_ref().map(|(_, view)| view)
    }

    /// The multisampled depth, when it was made at `width` x `height`: what
    /// a pass drawing against the scene's own samples reads.
    pub(crate) fn depth_at(&self, width: u32, height: u32) -> Option<&wgpu::TextureView> {
        match &self.view.depth {
            Some((texture, view))
                if texture.size().width == width && texture.size().height == height =>
            {
                Some(view)
            }
            _ => None,
        }
    }

    /// Lazily (re)create the MSAA color+depth targets at the given size,
    /// and the colour again alone when the resolve changed what it must
    /// be made as.
    fn ensure_targets(&mut self, device: &wgpu::Device, samples: u32, width: u32, height: u32) {
        let bindable = self.color_resolve == MsaaResolve::Shader;
        let sized = self
            .view
            .color
            .as_ref()
            .is_some_and(|c| c.width == width && c.height == height);
        if sized {
            if self
                .view
                .color
                .as_ref()
                .is_some_and(|c| c.bindable == bindable)
            {
                return;
            }
            self.view.color = Some(self.make_color(device, samples, width, height));
            return;
        }
        self.view.color = Some(self.make_color(device, samples, width, height));
        let depth = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("MSAA Scene Depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        self.view.depth = Some((depth, depth_view));
    }

    /// The multisampled colour target, readable by the shader resolve (and
    /// with its bind group) while colour is resolved by shader.
    fn make_color(
        &self,
        device: &wgpu::Device,
        samples: u32,
        width: u32,
        height: u32,
    ) -> MsaaColor {
        let bindable = self.color_resolve == MsaaResolve::Shader;
        let mut usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        if bindable {
            usage |= wgpu::TextureUsages::TEXTURE_BINDING;
        }
        let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("MSAA Scene Color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let resolve_bind = match (&self.color_pipeline, bindable) {
            (Some(ColorResolve { layout, .. }), true) => Some(device.create_bind_group_counted(
                &wgpu::BindGroupDescriptor {
                    label: Some("Color Resolve Bind Group"),
                    layout,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    }],
                },
            )),
            _ => None,
        };
        MsaaColor {
            texture,
            view,
            width,
            height,
            bindable,
            resolve_bind,
        }
    }

    /// Lazily create the colour resolve's pipeline (#1941).
    fn ensure_color_pipeline(&mut self, device: &wgpu::Device) {
        if self.color_pipeline.is_some() {
            return;
        }
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Color Resolve Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../color_resolve.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Color Resolve Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: true,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Color Resolve Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Color Resolve Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_resolve"),
                targets: &[Some(HDR_FORMAT.into())],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        // `prepare` makes it before the targets, so every colour target
        // made to be read has its bind group
        self.color_pipeline = Some(ColorResolve { pipeline, layout });
    }

    /// Resolve the 4x colour into `hdr` by shader, when colour is resolved
    /// so (#1941); nothing when the render pass resolved it. Called after
    /// each scene pass, where the render pass's own resolve would have
    /// landed: before the fog veil's copy and the features' grab read it.
    pub(crate) fn resolve_color_into(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        hdr: &wgpu::TextureView,
    ) {
        if self.color_resolve != MsaaResolve::Shader {
            return;
        }
        let (Some(ColorResolve { pipeline, .. }), Some(bind)) = (
            &self.color_pipeline,
            self.view
                .color
                .as_ref()
                .and_then(|c| c.resolve_bind.as_ref()),
        ) else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Color Resolve Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: hdr,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    // Every pixel is written
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Lazily create the sample-0 depth-resolve pipeline (ADR 0058).
    fn ensure_resolve_pipeline(&mut self, device: &wgpu::Device) {
        if self.resolve.is_some() {
            return;
        }
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Depth Resolve Shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../depth_resolve.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Depth Resolve Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: true,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Depth Resolve Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Depth Resolve Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fullscreen"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_resolve"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        self.resolve = Some(DepthResolve { pipeline, layout });
    }

    /// Copy sample 0 of the MSAA depth into a single-sample depth view via
    /// a fullscreen frag-depth pass, so SSAO/DoF/fog/volumetric/ocean-grab
    /// consumers stay unchanged (ADR 0058).
    pub(crate) fn resolve_depth_into(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target_depth_view: &wgpu::TextureView,
    ) {
        let Some(DepthResolve { pipeline, layout }) = &self.resolve else {
            return;
        };
        let msaa_depth_view = match &self.view.depth {
            Some((_, v)) => v,
            None => return,
        };
        let bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some("Depth Resolve Bind Group"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(msaa_depth_view),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Depth Resolve Pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: target_depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::MsaaResolve;

    /// Only DX12 resolves by shader (#1941): every other backend keeps the
    /// render pass's resolve, so its frames are the bytes they were.
    #[test]
    fn only_dx12_resolves_colour_by_shader() {
        use wgpu::Backend::*;
        assert_eq!(MsaaResolve::for_backend(Dx12), MsaaResolve::Shader);
        for backend in [Vulkan, Metal, Gl, BrowserWebGpu, Noop] {
            assert_eq!(
                MsaaResolve::for_backend(backend),
                MsaaResolve::Hardware,
                "{backend:?}"
            );
        }
    }
}
