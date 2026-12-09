//! A water body on the GPU (ADR 0094): a lake or a river drawn with the
//! ocean's shader. The mesh is flint-geometry's plain data
//! ([`WaterBodyMesh`], [`WaterVertex`]); here are its buffers, its uniform
//! block and its vertex layout (#1741, from flint-render's `water_body.rs`).
//!
//! Bodies come from two places: the `water_body` scene component (a lake's
//! outline or a river's path), and [`OceanFeature::set_body`](super::OceanFeature::set_body)
//! for a game's own mesh. Both draw after the sea, depth-tested, so a lake
//! above sea level hides the sea under it.

use crate::look::OceanVisuals;
use bytemuck::{Pod, Zeroable};
use flint_geometry::water_body::{WaterBodyLook, WaterBodyMesh, WaterVertex};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice};

/// [`WaterVertex`]'s layout: the ocean shader's `vs_body` input.
pub fn water_vertex_desc() -> wgpu::VertexBufferLayout<'static> {
    const ATTRIBS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<WaterVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBS,
    }
}

/// Per-body uniforms: layout must match `BodyUniforms` in ocean_shader.wgsl.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct WaterBodyUniformsGpu {
    pub deep_color: [f32; 4],
    pub shallow_color: [f32; 4],
    /// [wave_scale, flow_foam, flow_period (0 = still), shore_foam].
    pub params: [f32; 4],
}

impl WaterBodyUniformsGpu {
    /// The uniform block for a body with `look`, its missing colours taken
    /// from the sea's. `flowing` says whether any vertex moves (still water
    /// skips the flow's second wave evaluation).
    pub fn of(look: &WaterBodyLook, sea: &OceanVisuals, flowing: bool) -> Self {
        Self {
            deep_color: look.deep_color.unwrap_or(sea.deep_color),
            shallow_color: look.shallow_color.unwrap_or(sea.shallow_color),
            params: [
                look.wave_scale,
                if flowing { look.flow_foam } else { 0.0 },
                if flowing { look.flow_period } else { 0.0 },
                look.shore_foam,
            ],
        }
    }

    /// The sea itself, as a body: its own colours, full waves, no flow,
    /// its own shoreline band.
    pub fn sea(sea: &OceanVisuals) -> Self {
        Self {
            deep_color: sea.deep_color,
            shallow_color: sea.shallow_color,
            params: [1.0, 0.0, 0.0, 1.0],
        }
    }
}

/// A body on the GPU.
pub(crate) struct GpuWaterBody {
    pub vertex_buffer: CountedBuffer,
    pub index_buffer: CountedBuffer,
    pub index_count: u32,
    pub uniform_buffer: CountedBuffer,
    /// Group 1: the shared ocean uniforms and this body's.
    pub bind_group: wgpu::BindGroup,
    pub look: WaterBodyLook,
    pub flowing: bool,
}

impl GpuWaterBody {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        ocean_uniforms: &wgpu::Buffer,
        label: &str,
        mesh: &WaterBodyMesh,
        look: WaterBodyLook,
    ) -> Self {
        let vertex_buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("Water Body {label} Vertices")),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let index_buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some(&format!("Water Body {label} Indices")),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let uniform_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some(&format!("Water Body {label} Uniforms")),
            size: std::mem::size_of::<WaterBodyUniformsGpu>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ocean_uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform_buffer.as_entire_binding(),
                },
            ],
            label: Some(&format!("Water Body {label} Bind Group")),
        });
        let flowing = mesh
            .vertices
            .iter()
            .any(|v| v.flow[0] != 0.0 || v.flow[1] != 0.0);
        Self {
            vertex_buffer,
            index_buffer,
            index_count: mesh.indices.len() as u32,
            uniform_buffer,
            bind_group,
            look,
            flowing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_struct_matches_wgsl_layout() {
        assert_eq!(std::mem::size_of::<WaterBodyUniformsGpu>(), 48);
        assert_eq!(water_vertex_desc().array_stride, 32);
    }

    #[test]
    fn still_water_needs_no_flow_pass() {
        let sea = OceanVisuals::default();
        let look = WaterBodyLook {
            deep_color: Some([0.1, 0.2, 0.3, 1.0]),
            ..Default::default()
        };
        let still = WaterBodyUniformsGpu::of(&look, &sea, false);
        assert_eq!(still.deep_color, [0.1, 0.2, 0.3, 1.0]);
        assert_eq!(still.shallow_color, sea.shallow_color);
        assert_eq!(still.params[1..3], [0.0, 0.0]);
        assert_eq!(WaterBodyUniformsGpu::of(&look, &sea, true).params[2], 2.0);
    }

    #[test]
    fn a_body_scales_the_sea_s_shore_band() {
        let sea = OceanVisuals::default();
        // The sea and a default body keep the ocean's band whole.
        assert_eq!(WaterBodyUniformsGpu::sea(&sea).params[3], 1.0);
        let default = WaterBodyLook::default();
        assert_eq!(
            WaterBodyUniformsGpu::of(&default, &sea, false).params[3],
            1.0
        );
        let stream: toml::Value = toml::from_str("shape = 'river'\nshore_foam = 0.25").unwrap();
        let reports = flint_ecs::ReadReports::new();
        let view = |v| flint_ecs::ComponentView::of("stream", "water_body", Some(v), &reports);
        let look = WaterBodyLook::from_component(&view(&stream));
        assert_eq!(look.shore_foam, 0.25);
        // Still or flowing, the band is the body's.
        assert_eq!(WaterBodyUniformsGpu::of(&look, &sea, false).params[3], 0.25);
        assert_eq!(WaterBodyUniformsGpu::of(&look, &sea, true).params[3], 0.25);
        let none: toml::Value = toml::from_str("shore_foam = -1").unwrap();
        assert_eq!(WaterBodyLook::from_component(&view(&none)).shore_foam, 0.0);
        assert!(reports.is_empty());
    }
}
