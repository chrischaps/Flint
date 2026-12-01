//! Headless rendering context for offscreen render-to-image

use crate::context::RenderError;
use crate::gpu_counts::CountedDevice;

/// Offscreen wgpu context that renders to a texture instead of a window surface
pub struct HeadlessContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    pub color_texture: wgpu::Texture,
    pub color_view: wgpu::TextureView,
    pub depth_texture: wgpu::Texture,
    pub depth_view: wgpu::TextureView,
    /// The adapter drawing, so a timing can say which GPU and backend it
    /// measured (#292: `WGPU_BACKEND` is otherwise invisible in the output).
    pub adapter_info: wgpu::AdapterInfo,
}

impl HeadlessContext {
    /// Create a new headless rendering context with the given dimensions
    pub async fn new(width: u32, height: u32) -> Result<Self, RenderError> {
        Self::with_features(width, height, wgpu::Features::empty()).await
    }

    /// [`new`](Self::new), also asking for `extra` features where the
    /// adapter has them (#1203: a replay's draw times want timestamps
    /// inside passes). The device gets what the adapter offers of them;
    /// ask `device.features()` what it got.
    pub async fn with_features(
        width: u32,
        height: u32,
        extra: wgpu::Features,
    ) -> Result<Self, RenderError> {
        let instance = crate::gpu_select::instance();

        let adapter = crate::gpu_select::request_adapter(&instance, None)
            .await
            .ok_or(RenderError::AdapterNotFound)?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("Flint Headless Device"),
                // Timestamps where the adapter has them, so the
                // renderer's GPU timing can be turned on (ADR 0108).
                // and the driver's pipeline cache where one is kept (#1358).
                required_features: adapter.features() & (wgpu::Features::TIMESTAMP_QUERY | extra)
                    | crate::driver_cache::features(&adapter),
                required_limits: wgpu::Limits::default(),
                memory_hints: Default::default(),
                ..Default::default()
            })
            .await
            .map_err(|e| RenderError::DeviceCreation(e.to_string()))?;
        crate::device_start(&device, &adapter.get_info());

        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let (color_texture, color_view, depth_texture, depth_view) =
            Self::targets(&device, format, width, height);

        Ok(Self {
            device,
            queue,
            format,
            width,
            height,
            color_texture,
            color_view,
            depth_texture,
            depth_view,
            adapter_info: adapter.get_info(),
        })
    }

    /// Give the context targets of a new size, on the same device (#329:
    /// `flint goldens` keeps one device for every case, and cases can ask
    /// for different sizes).
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) == (self.width, self.height) {
            return;
        }
        let (color_texture, color_view, depth_texture, depth_view) =
            Self::targets(&self.device, self.format, width, height);
        self.width = width;
        self.height = height;
        self.color_texture = color_texture;
        self.color_view = color_view;
        self.depth_texture = depth_texture;
        self.depth_view = depth_view;
    }

    /// The depth view, for the renderer, which keeps bind groups over it
    /// for as long as it is the same view (#379, #960).
    pub fn depth_target(&self) -> crate::bind_cache::DepthTarget<'_> {
        crate::bind_cache::DepthTarget::new(&self.depth_view)
    }

    fn targets(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> (
        wgpu::Texture,
        wgpu::TextureView,
        wgpu::Texture,
        wgpu::TextureView,
    ) {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let color_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Headless Color Texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            // A HUD paints through the plain twin, as the player's does
            // (`hud_view`, #731)
            view_formats: &[format.remove_srgb_suffix()],
        });
        let color_view = color_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Headless Depth Texture"),
            size,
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
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());
        (color_texture, color_view, depth_texture, depth_view)
    }

    /// Read rendered pixels back from the color texture as tightly-packed RGBA bytes
    pub async fn read_pixels(&self) -> Result<Vec<u8>, RenderError> {
        let bytes_per_pixel = 4u32;
        let unpadded_bytes_per_row = self.width * bytes_per_pixel;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;

        let buffer_size = (padded_bytes_per_row * self.height) as u64;
        let staging_buffer = self.device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Pixel Readback Buffer"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Readback Encoder"),
            });

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.color_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        self.queue.submit(std::iter::once(encoder.finish()));

        let buffer_slice = staging_buffer.slice(..);

        let (tx, rx) = std::sync::mpsc::channel();
        buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let _ = crate::wait_for_gpu(&self.device);

        rx.recv()
            .map_err(|e| RenderError::BufferReadFailed(e.to_string()))?
            .map_err(|e| RenderError::BufferReadFailed(e.to_string()))?;

        let data = buffer_slice
            .get_mapped_range()
            .expect("mapped buffer range");

        // Strip row padding if present
        let mut pixels = Vec::with_capacity((self.width * self.height * bytes_per_pixel) as usize);
        for row in 0..self.height {
            let start = (row * padded_bytes_per_row) as usize;
            let end = start + unpadded_bytes_per_row as usize;
            pixels.extend_from_slice(&data[start..end]);
        }

        drop(data);
        staging_buffer.unmap();

        Ok(pixels)
    }

    /// A view of the colour target in its format without the sRGB suffix,
    /// for an egui pass (#731): as the player's `RenderContext::hud_view`,
    /// so a HUD blends in display space (#428).
    pub fn hud_view(&self) -> wgpu::TextureView {
        self.color_texture
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.format.remove_srgb_suffix()),
                ..Default::default()
            })
    }

    /// Aspect ratio of this context
    pub fn aspect_ratio(&self) -> f32 {
        self.width as f32 / self.height as f32
    }
}
