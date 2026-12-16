//! The trails in a frame capture (#2345, ADR 0141 section 9): the store as
//! the frame drew it, so `flint frame replay` draws its ribbons again.
//!
//! The arena is `trails.bin` (its [`TrailPoint`]s, byte for byte); the
//! section holds the rest: the game time the points are aged against, the
//! reveal, each strip (`[first point, points, slot, blend]`) and each
//! slot's style as drawn (colours, widths, lifetime, least pixels,
//! brightness). How a ribbon is laid isn't kept: a replay feeds nothing.
//! A strip's box and step are measured again from its points.
//!
//! `"arena": "points"` marks the arena of #2366, a point once; a capture
//! made before it, of two 32-byte vertices a point, is refused.

use crate::store::{Reveal, TrailBlend, TrailDraw, TrailPoint, TrailStore, TrailStyle};
use serde_json::{json, Value};

fn blend_name(blend: TrailBlend) -> &'static str {
    match blend {
        TrailBlend::Additive => "additive",
        TrailBlend::Alpha => "alpha",
    }
}

/// The section a capture keeps for `store`.
pub(super) fn section(store: &TrailStore) -> Value {
    let reveal = store.reveal();
    let draws: Vec<Value> = store
        .draws()
        .iter()
        .map(|d| json!([d.first, d.count, d.slot, blend_name(d.blend)]))
        .collect();
    let slots: Vec<Value> = store
        .slots()
        .iter()
        .map(|s| {
            json!({
                "color": s.color,
                "color_end": s.color_end,
                "width": s.width,
                "width_end": s.width_end,
                "lifetime": s.lifetime,
                "min_pixels": s.min_pixels,
                "brightness": s.brightness,
            })
        })
        .collect();
    json!({
        "arena": ARENA,
        "now": store.now(),
        "reveal": [reveal.until, reveal.glow],
        "draws": draws,
        "slots": slots,
    })
}

/// What the arena in `trails.bin` is: [`TrailPoint`]s.
const ARENA: &str = "points";

fn f32_of(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}

fn color_of(v: &Value) -> Option<[f32; 4]> {
    let a = v.as_array()?;
    let mut out = [0.0; 4];
    for (o, x) in out.iter_mut().zip(a) {
        *o = f32_of(x)?;
    }
    (a.len() == 4).then_some(out)
}

/// The store `section` and the arena's bytes make again: `None` when
/// either is not what [`section`] wrote, or a strip reaches past the arena.
pub(super) fn store(section: &Value, bytes: &[u8]) -> Option<TrailStore> {
    if section.get("arena")?.as_str()? != ARENA {
        return None;
    }
    let size = std::mem::size_of::<TrailPoint>();
    if !bytes.len().is_multiple_of(size) {
        return None;
    }
    let points: Vec<TrailPoint> = bytes
        .chunks_exact(size)
        .map(bytemuck::pod_read_unaligned)
        .collect();
    let mut draws = Vec::new();
    for d in section.get("draws")?.as_array()? {
        let d = d.as_array()?;
        let n = |i: usize| d.get(i).and_then(Value::as_u64).map(|x| x as u32);
        let (first, count) = (n(0)?, n(1)?);
        let blend = match d.get(3)?.as_str()? {
            "alpha" => TrailBlend::Alpha,
            _ => TrailBlend::Additive,
        };
        if count < 2 || first.checked_add(count)? as usize > points.len() {
            return None;
        }
        draws.push(TrailDraw::measured(&points, first, count, n(2)?, blend));
    }
    let mut slots = Vec::new();
    for s in section.get("slots")?.as_array()? {
        let n = |k: &str| s.get(k).and_then(f32_of);
        slots.push(TrailStyle {
            color: color_of(s.get("color")?)?,
            color_end: color_of(s.get("color_end")?)?,
            width: n("width")?,
            width_end: n("width_end")?,
            lifetime: n("lifetime")?,
            min_pixels: n("min_pixels")?,
            brightness: n("brightness")?,
            ..TrailStyle::default()
        });
    }
    if draws.iter().any(|d| d.slot as usize >= slots.len()) {
        return None;
    }
    let reveal = section.get("reveal")?.as_array()?;
    let reveal = Reveal {
        until: f32_of(reveal.first()?)?,
        glow: f32_of(reveal.get(1)?)?,
    };
    let now = f32_of(section.get("now")?)?;
    Some(TrailStore::replayed(points, draws, slots, now, reveal))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store goes into a capture and comes back drawing the same strips,
    /// styles, time and reveal over the same arena.
    #[test]
    fn a_store_round_trips_through_a_capture() {
        let style = TrailStyle {
            color: [1.0, 0.5, 0.25, 1.0],
            min_pixels: 2.0,
            blend: TrailBlend::Alpha,
            ..TrailStyle::default()
        };
        let mut store = TrailStore::new();
        for n in 0..200 {
            store.begin(n as f32 / 60.0);
            let t = n as f32 * 0.1;
            store.feed(7, [t.cos() * 5.0, 1.0, t.sin() * 5.0], &style);
            store.settle();
        }
        store.set_reveal(Reveal::up_to(2.5, 0.5));
        let section = section(&store);
        let bytes = bytemuck::cast_slice(store.points()).to_vec();
        // Through text, as inputs.json holds it
        let section: Value = serde_json::from_str(&section.to_string()).unwrap();
        let back = super::store(&section, &bytes).expect("it reads back");
        assert_eq!(back.points(), store.points());
        // The same strips, their boxes measured again from their points
        assert_eq!(back.draws().len(), store.draws().len());
        for (b, s) in back.draws().iter().zip(store.draws()) {
            assert_eq!(
                (b.first, b.count, b.slot, b.blend),
                (s.first, s.count, s.slot, s.blend)
            );
            for i in 0..3 {
                assert!(s.lo[i] <= b.lo[i] && b.hi[i] <= s.hi[i]);
            }
        }
        assert_eq!(back.now(), store.now());
        assert_eq!(back.reveal(), store.reveal());
        assert_eq!(back.slots().len(), store.slots().len());
        assert_eq!(back.slots()[0].color, style.color);
        assert_eq!(back.slots()[0].min_pixels, 2.0);
        assert_ne!(back.uid(), store.uid(), "a renderer uploads it whole");
        // A strip past the arena is refused, not drawn out of bounds
        assert!(super::store(&section, &bytes[..bytes.len() / 2]).is_none());
        // As is a capture of the arena before #2366, two vertices a point
        let mut old = section.clone();
        old.as_object_mut().unwrap().remove("arena");
        assert!(super::store(&old, &bytes).is_none());
    }
}
