//! Rendering statistics collected per frame

/// One render feature kind's share of a frame (#1738).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct KindStats {
    /// The kind's name (`KindAnswers::name`).
    pub name: String,
    pub draws: u32,
    pub triangles: u32,
    /// The instances a feature's listed draw drew (#1742: the grass
    /// package's tufts, read back a frame or so late); 0 for a kind's.
    pub instances: u32,
}

/// All rendering metrics for a single frame.
///
/// The `collect_stats()` method on `SceneRenderer` populates the draw call
/// and triangle fields. Timing (`fps`, `frame_time_ms`) and `resolution`
/// are set by the caller (player or viewer) since they own the timing source.
///
/// Serializable for a frame's description (#1084), `gpu_passes` left out
/// (each described pass carries its own time).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct RenderStats {
    // Timing (set by caller)
    pub fps: f32,
    pub frame_time_ms: f32,
    // Totals
    pub draw_calls: u32,
    pub triangles: u32,
    /// Of `draw_calls`: living props' echoes. 0 since #1744: they are the
    /// rig package's `Echo` kind, counted in [`kinds`](Self::kinds).
    pub echo_draws: u32,
    // Per-system breakdown
    pub entity_draws: u32,
    /// Opaque and transparent mesh draws skipped because their bounds were
    /// outside the camera frustum. Not counted in `draw_calls`.
    pub culled_draws: u32,
    /// Of `culled_draws`, those set aside for their level of detail or past
    /// their draw distance (#56), not by the frustum.
    pub lod_culled_draws: u32,
    pub skinned_draws: u32,
    pub transparent_draws: u32,
    pub billboard_draws: u32,
    /// Each render feature kind's draws and triangles (#1738: the particles
    /// package's `Particles`; #1740: the terrain package's `Terrain`, a
    /// chunk the draw, where `terrain_draws` was), in the renderer's kind
    /// order, then what a feature's band places list by what they draw
    /// (#1665: the sprite package's `Sprite batch`, once the frame's
    /// `sprite_batches`; #1742: the grass package's `Grass`, with its tufts
    /// as `instances`, where `grass_instances` was); a kind with no draw
    /// this frame is left out. Its draws are in `draw_calls`, and a kind's
    /// in `entity_draws` or `transparent_draws` too.
    pub kinds: Vec<KindStats>,
    /// The scene pass's instanced draws (#1824), one a mesh and material,
    /// each counted once in `draw_calls`.
    pub instanced_batches: u32,
    /// The copies those draws drew: `entity_draws` holds them one each.
    pub instanced_copies: u32,
    /// The last extraction kept the batches of the one before (#1967: no
    /// item that could join one came, went or changed its mesh, material
    /// or sidedness), reading only the copies' matrices again. CPU work,
    /// not the picture, so a frame's description leaves it out.
    #[serde(skip)]
    pub instanced_kept: bool,
    /// The model entities the last extraction pushed as they were the
    /// frame before (#1831: still, nothing they read changed), and those
    /// it read afresh. CPU work, not the picture, so a frame's description
    /// leaves them out.
    #[serde(skip)]
    pub kept_entities: u32,
    #[serde(skip)]
    pub read_entities: u32,
    // Shadow pass (estimated)
    pub shadow_draw_calls: u32,
    pub shadow_triangles: u32,
    // GPU time (ADR 0108): empty unless the renderer's GPU timing is on and
    // the device can time. Smoothed, and a frame or more late.
    /// Each timed scope, in the order the frame began them.
    #[serde(skip)]
    pub gpu_passes: Vec<crate::gpu_timer::GpuPassTime>,
    /// From the frame's first timestamp to its last; 0 when untimed.
    pub gpu_frame_ms: f32,
    /// Whether the adapter's timestamps read as pass times (#1316): when
    /// they don't, a reader says so in place of `gpu_passes`.
    #[serde(skip)]
    pub gpu_timestamps: crate::gpu_timer::TimestampHealth,
    /// The auto exposure meter as last read back (#1920): its adapted EV
    /// and target, a frame or two late, like the GPU times; `None` while
    /// auto exposure is off or before a reading. F2 and `--perf` say it
    /// with `auto_exposure::reading_words`.
    #[serde(skip)]
    pub exposure: Option<crate::auto_exposure::ExposureState>,
    // Stylize memory (#302): the textures the style chain holds (pings,
    // the display stage's input, styles' own intermediates), made since
    // the last resize.
    pub style_targets: u32,
    pub style_target_bytes: u64,
    /// Output-size textures in the surface format: the style chain's, any
    /// a style keeps of its own (watercolor's two washes), and FXAA's
    /// intermediate. The chain and FXAA together hold two at most.
    pub full_size_targets: u32,
    /// What the last frame created and wrote on the GPU (#1091,
    /// `gpu_counts`): zero objects on a steady frame.
    pub gpu_calls: crate::gpu_counts::GpuCalls,
    /// Texture memory the renderer knows it holds, by class, and its mesh
    /// buffers (#1091).
    pub gpu_memory: crate::gpu_counts::GpuMemory,
    /// The device's live `(buffers, textures)` bytes, where wgpu tracks
    /// them (set by the caller, `gpu_counts::device_memory`).
    pub device_memory: Option<(u64, u64)>,
    // Screen info (set by caller)
    pub resolution: [u32; 2],
    /// The size the 3D scene is drawn at: `resolution` at render scale 1
    /// (#122). Set by the renderer.
    pub scene_resolution: [u32; 2],
}

/// Format a count for display: 1234 → "1.2K", 1234567 → "1.2M", 42 → "42"
pub fn format_count(n: u32) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        format!("{}", n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_count_small_numbers() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(42), "42");
        assert_eq!(format_count(999), "999");
    }

    #[test]
    fn format_count_thousands() {
        assert_eq!(format_count(1000), "1.0K");
        assert_eq!(format_count(1234), "1.2K");
        assert_eq!(format_count(9999), "10.0K");
        assert_eq!(format_count(142_300), "142.3K");
    }

    #[test]
    fn format_count_millions() {
        assert_eq!(format_count(1_000_000), "1.0M");
        assert_eq!(format_count(1_234_567), "1.2M");
        assert_eq!(format_count(48_000_000), "48.0M");
    }

    #[test]
    fn default_stats_all_zeros() {
        let stats = RenderStats::default();
        assert_eq!(stats.fps, 0.0);
        assert_eq!(stats.draw_calls, 0);
        assert_eq!(stats.triangles, 0);
        assert_eq!(stats.resolution, [0, 0]);
    }
}
