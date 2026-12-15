//! The ocean package's component names (#1741; they were
//! `flint_geometry::components`'), each with its schema in the package's
//! `schemas/components/`.

/// A sea: its waves (flint-geometry's `OceanParams`) and its look
/// ([`OceanVisuals`](crate::OceanVisuals)). One a scene.
pub const OCEAN: &str = "ocean";
/// A hull the sea foams round (#749): its half extents on the water.
pub const OCEAN_CONTACT: &str = "ocean_contact";
/// Water on a mesh of its own: a lake at its level or a river down its path (ADR 0094).
pub const WATER_BODY: &str = "water_body";
/// The surface at the scene's `[environment] water_surface` seen from
/// below (#2319): Snell's window and the mirror past it. One a scene.
pub const WATER_UNDERSIDE: &str = "water_underside";
