//! The flight package (#2346): a craft that flies with six degrees of
//! freedom, flown once each fixed physics step, and the chase camera that
//! follows it through loops and rolls. The walker's (`first-person`) and
//! the car's (`vehicle`) counterpart, written against the Package API
//! alone as the vehicle package is.
//!
//! - A `flight_controller` on an entity with a dynamic `rigidbody` and a
//!   `collider`: its speeds, its turn rates, its grip, its assists.
//! - `flight_input`, which a player's actions (`flight_controller.pilot =
//!   "player"`, the default) and an AI's script both write: the stick, the
//!   throttle, a strafe, a boost, and a point to steer toward.
//! - `flight_state`, written for scripts at the frame's `PreScripts`.
//! - `flight_camera`, on the craft the game is played as: the package
//!   places the kernel's eye behind it at the frame's `View` stage.
//! - [`player`]: the package's player part, [`player::PACKAGE`]: the
//!   subsystem, the camera and the `flight` script module
//!   (`flight_steer_toward`, `flight_velocity`).
//!
//! The flight model itself is [`player::model`]: arcade rates and grip,
//! the measured choices in the book's page (`packages/flight/docs`).

/// The craft's tuning: `schemas/components/flight_controller.toml`.
pub const FLIGHT_CONTROLLER: &str = "flight_controller";
/// What flies it each step: `flight_input.toml`.
pub const FLIGHT_INPUT: &str = "flight_input";
/// What it is doing, for scripts: `flight_state.toml`.
pub const FLIGHT_STATE: &str = "flight_state";
/// The camera follows it, and the game is played as it:
/// `flight_camera.toml`.
pub const FLIGHT_CAMERA: &str = "flight_camera";

/// The package's name, as its manifest (`packages/flight/package.toml`)
/// says it.
pub const PACKAGE_NAME: &str = "flight";

#[cfg(feature = "player")]
pub mod player;
