//! What a frame's particles are as plain data (ADR 0068, ADR 0141 section 6,
//! #1738): the GPU instance, the blend that keys a pipeline, one emitter's
//! draw, and [`ParticleFrame`], the frame's whole packed stream, which the
//! package lends the renderer as its render feature's input
//! (`FrameInputs::features`).
//!
//! These were flint-render's from #1615 to #1738, while the renderer drew
//! particles itself. They need no GPU: the simulation packs them, the
//! package's render half (`render`, behind the crate's `render` feature)
//! uploads them, and a frame capture writes them (`particles.bin` is the
//! instances' bytes), so a build without a GPU still reads a capture.

use bytemuck::{Pod, Zeroable};
use flint_core::EntityId;
use serde::{Deserialize, Serialize};

/// GPU instance data, matching WGSL's `ParticleInstance`: 64 bytes, four
/// rows of vec4. This is the one sim to GPU contract (ADR 0068): the
/// simulation packs it, the instance buffer holds it and a frame capture's
/// `particles.bin` is its bytes, so a future compute path only has to write
/// the same layout.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
pub struct ParticleInstance {
    /// xyz = world position, w = width (size.x)
    pub pos_size: [f32; 4],
    /// rgba tint
    pub color: [f32; 4],
    /// x = rotation, y = frame, z = frames_x, w = frames_y
    pub rotation_frame: [f32; 4],
    /// xyz = velocity pre-scaled by the emitter's stretch factor (all zero
    /// disables velocity-aligned stretching); w = height (size.y).
    pub vel_stretch: [f32; 4],
}

/// Blend mode for particle rendering
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[serde(rename_all = "lowercase")]
pub enum ParticleBlendMode {
    #[default]
    Alpha,
    Additive,
    /// The image is premultiplied (its rgb already times its alpha) and the
    /// colour straight, premultiplied in the shader (`One, OneMinusSrcAlpha`).
    /// Untextured, it draws the soft disc premultiplied (#1722).
    Premultiplied,
    /// Darkens what is behind it toward itself times the colour, by alpha:
    /// `dst * mix(1, rgb, a)`, straight image and colour, never brighter
    /// (`Dst, OneMinusSrcAlpha` over `rgb * a`, #1722).
    Multiply,
}

impl ParticleBlendMode {
    pub const ALL: [ParticleBlendMode; 4] = [
        ParticleBlendMode::Alpha,
        ParticleBlendMode::Additive,
        ParticleBlendMode::Premultiplied,
        ParticleBlendMode::Multiply,
    ];

    /// Stable index into per-blend pipeline arrays.
    pub fn index(self) -> usize {
        match self {
            ParticleBlendMode::Alpha => 0,
            ParticleBlendMode::Additive => 1,
            ParticleBlendMode::Premultiplied => 2,
            ParticleBlendMode::Multiply => 3,
        }
    }

    /// Additive blending is order-independent and is always drawn last.
    pub fn is_order_independent(self) -> bool {
        matches!(self, ParticleBlendMode::Additive)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "alpha" => Some(Self::Alpha),
            "additive" => Some(Self::Additive),
            "premultiplied" => Some(Self::Premultiplied),
            "multiply" => Some(Self::Multiply),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ParticleBlendMode::Alpha => "alpha",
            ParticleBlendMode::Additive => "additive",
            ParticleBlendMode::Premultiplied => "premultiplied",
            ParticleBlendMode::Multiply => "multiply",
        }
    }
}

/// One emitter's draw, borrowed from a [`ParticleFrame`]: its packed
/// instances and what they draw with. The system makes one per emitter with
/// alive particles, in its deterministic instance order (`ParticleSync`'s
/// `EntityId` order, #858).
#[derive(Clone, Copy, Debug, Default)]
pub struct ParticleDraw<'a> {
    /// The emitting entity; `None` for a detached burst.
    pub entity_id: Option<EntityId>,
    pub emitter_index: usize,
    pub emitter_name: &'a str,
    pub instances: &'a [ParticleInstance],
    pub blend_mode: ParticleBlendMode,
    /// The sprite's texture name; empty draws the soft disc.
    pub texture: &'a str,
    pub frames_x: u32,
    pub frames_y: u32,
    /// View distance of the emitter origin (larger = farther); order-dependent
    /// blends draw far to near.
    pub sort_key: f32,
    pub soft_distance: f32,
    pub fade_near: f32,
    pub fade_far: f32,
    pub lighting: f32,
    pub fog: bool,
    pub stretch: f32,
}

/// One emitter's draw in a [`ParticleFrame`]: a range of its instances and
/// what the range draws with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameDraw {
    pub entity_id: Option<EntityId>,
    pub emitter_index: usize,
    pub emitter_name: String,
    /// Its first instance in [`ParticleFrame::instances`], and how many.
    pub first: u32,
    pub count: u32,
    pub blend_mode: ParticleBlendMode,
    pub texture: String,
    pub frames_x: u32,
    pub frames_y: u32,
    pub sort_key: f32,
    pub soft_distance: f32,
    pub fade_near: f32,
    pub fade_far: f32,
    pub lighting: f32,
    pub fog: bool,
    pub stretch: f32,
}

/// The frame's particles: every alive particle packed into one stream, and
/// each emitter's draw over a range of it. What the package lends the
/// renderer's frame (its render feature's input, ADR 0141 section 6), and
/// what a frame capture keeps (`replay/particles/`). The system packs into
/// the one it keeps, its draws' room reused (strings and all), so a steady
/// frame allocates nothing for it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParticleFrame {
    pub instances: Vec<ParticleInstance>,
    pub draws: Vec<FrameDraw>,
}

impl ParticleFrame {
    /// Each emitter's draw, over its instances. A draw whose range runs
    /// past the stream (a capture cut short) is left out.
    pub fn iter(&self) -> impl Iterator<Item = ParticleDraw<'_>> + '_ {
        self.draws.iter().filter_map(|d| {
            let (first, count) = (d.first as usize, d.count as usize);
            Some(ParticleDraw {
                entity_id: d.entity_id,
                emitter_index: d.emitter_index,
                emitter_name: &d.emitter_name,
                instances: self.instances.get(first..first + count)?,
                blend_mode: d.blend_mode,
                texture: &d.texture,
                frames_x: d.frames_x,
                frames_y: d.frames_y,
                sort_key: d.sort_key,
                soft_distance: d.soft_distance,
                fade_near: d.fade_near,
                fade_far: d.fade_far,
                lighting: d.lighting,
                fog: d.fog,
                stretch: d.stretch,
            })
        })
    }

    /// Empty, its room kept.
    pub fn clear(&mut self) {
        self.instances.clear();
        self.draws.clear();
    }

    /// Particles in the frame.
    pub fn len(&self) -> usize {
        self.instances.len()
    }

    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }

    /// The frame of `draws`, their instances copied into one stream in
    /// order: what a host with draws of its own hands the renderer.
    pub fn of(draws: &[ParticleDraw<'_>]) -> Self {
        let mut out = Self::default();
        for d in draws {
            out.push(d);
        }
        out
    }

    /// One more emitter's draw, its instances after the last.
    pub fn push(&mut self, d: &ParticleDraw<'_>) {
        let first = self.instances.len() as u32;
        self.instances.extend_from_slice(d.instances);
        self.draws.push(FrameDraw {
            entity_id: d.entity_id,
            emitter_index: d.emitter_index,
            emitter_name: d.emitter_name.to_string(),
            first,
            count: d.instances.len() as u32,
            blend_mode: d.blend_mode,
            texture: d.texture.to_string(),
            frames_x: d.frames_x,
            frames_y: d.frames_y,
            sort_key: d.sort_key,
            soft_distance: d.soft_distance,
            fade_near: d.fade_near,
            fade_far: d.fade_far,
            lighting: d.lighting,
            fog: d.fog,
            stretch: d.stretch,
        });
    }
}

/// One emitter's draw in a capture's `replay/particles/particles.bin`
/// (#1089): `count` packed [`ParticleInstance`]s (16 little-endian f32
/// each: `pos_size`, `color`, `rotation_frame`, `vel_stretch`) from
/// instance `first`, with what the renderer drew them with. The file is the
/// frame's whole packed stream, camera-sorted as drawn. The same fields as a
/// capture before #1738 wrote in `inputs.json`'s top-level `particles`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmitterDraw {
    /// The emitting entity by name; `None` for a detached burst.
    pub entity: Option<String>,
    pub emitter: String,
    pub emitter_index: usize,
    pub first: u32,
    pub count: u32,
    /// The blend, as Rust prints it (`Alpha`, `Additive`...).
    pub blend: String,
    pub texture: String,
    pub frames: [u32; 2],
    pub sort_key: f32,
    pub soft_distance: f32,
    pub fade_near: f32,
    pub fade_far: f32,
    pub lighting: f32,
    pub fog: bool,
    pub stretch: f32,
}

impl EmitterDraw {
    /// `d` as a capture writes it, its entity named by `name`.
    pub fn of(d: &FrameDraw, name: impl Fn(EntityId) -> String) -> Self {
        Self {
            entity: d.entity_id.map(name),
            emitter: d.emitter_name.clone(),
            emitter_index: d.emitter_index,
            first: d.first,
            count: d.count,
            blend: format!("{:?}", d.blend_mode),
            texture: d.texture.clone(),
            frames: [d.frames_x, d.frames_y],
            sort_key: d.sort_key,
            soft_distance: d.soft_distance,
            fade_near: d.fade_near,
            fade_far: d.fade_far,
            lighting: d.lighting,
            fog: d.fog,
            stretch: d.stretch,
        }
    }

    /// The draw again (a capture names its entity, so `entity_id` is
    /// `None`, as a replay always drew it).
    pub fn draw(&self) -> FrameDraw {
        use ParticleBlendMode as B;
        FrameDraw {
            entity_id: None,
            emitter_index: self.emitter_index,
            emitter_name: self.emitter.clone(),
            first: self.first,
            count: self.count,
            blend_mode: match self.blend.as_str() {
                "Additive" => B::Additive,
                "Premultiplied" => B::Premultiplied,
                "Multiply" => B::Multiply,
                _ => B::Alpha,
            },
            texture: self.texture.clone(),
            frames_x: self.frames[0],
            frames_y: self.frames[1],
            sort_key: self.sort_key,
            soft_distance: self.soft_distance,
            fade_near: self.fade_near,
            fade_far: self.fade_far,
            lighting: self.lighting,
            fog: self.fog,
            stretch: self.stretch,
        }
    }
}

impl ParticleFrame {
    /// The frame from a capture: its `particles.bin` and the draws that
    /// index it. An instance cut short at the stream's end is dropped.
    pub fn read(bytes: &[u8], emitters: &[EmitterDraw]) -> Self {
        let size = std::mem::size_of::<ParticleInstance>();
        let whole = bytes.len() / size * size;
        Self {
            instances: bytemuck::pod_collect_to_vec(&bytes[..whole]),
            draws: emitters.iter().map(EmitterDraw::draw).collect(),
        }
    }

    /// Its stream as `particles.bin` holds it.
    pub fn bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.instances)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The instance is the WGSL struct's 64 bytes, and a capture's
    /// `particles.bin` is read back by that size (ADR 0068, #1089).
    #[test]
    fn the_instance_is_sixty_four_bytes_in_four_rows() {
        assert_eq!(std::mem::size_of::<ParticleInstance>(), 64);
        assert_eq!(std::mem::align_of::<ParticleInstance>(), 4);
        let i = ParticleInstance {
            pos_size: [1.0, 2.0, 3.0, 4.0],
            color: [5.0, 6.0, 7.0, 8.0],
            rotation_frame: [9.0, 10.0, 11.0, 12.0],
            vel_stretch: [13.0, 14.0, 15.0, 16.0],
        };
        let floats: &[f32] = bytemuck::cast_slice(std::slice::from_ref(&i));
        assert_eq!(floats, (1..=16).map(|n| n as f32).collect::<Vec<_>>());
    }

    #[test]
    fn blend_index_matches_pipeline_order() {
        for (i, m) in ParticleBlendMode::ALL.iter().enumerate() {
            assert_eq!(m.index(), i);
        }
    }

    /// A frame written as a capture writes it reads back as it was, but for
    /// the entity, which a capture names.
    #[test]
    fn a_frame_round_trips_through_its_capture_form() {
        let inst = |x: f32| ParticleInstance {
            pos_size: [x, 0.0, 0.0, 1.0],
            ..Zeroable::zeroed()
        };
        let frame = ParticleFrame::of(&[
            ParticleDraw {
                emitter_name: "a",
                instances: &[inst(1.0), inst(2.0)],
                blend_mode: ParticleBlendMode::Multiply,
                texture: "smoke.png",
                frames_x: 2,
                frames_y: 3,
                ..Default::default()
            },
            ParticleDraw {
                emitter_name: "b",
                instances: &[inst(3.0)],
                blend_mode: ParticleBlendMode::Additive,
                ..Default::default()
            },
        ]);
        let emitters: Vec<EmitterDraw> = frame
            .draws
            .iter()
            .map(|d| EmitterDraw::of(d, |_| String::new()))
            .collect();
        let back = ParticleFrame::read(frame.bytes(), &emitters);
        assert_eq!(back, frame);
        assert_eq!(back.iter().map(|d| d.instances.len()).sum::<usize>(), 3);
    }
}
