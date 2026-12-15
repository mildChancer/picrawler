//! Rust port of the SunFounder PiCrawler motion library (`picrawler` 2.1.4)
//! and the parts of `robot_hat` 2.5.x it drives the servos with.
//!
//! The port matches the Python code exactly, quirks included; see
//! `rust/PLAN.md` for the parity contract, the quirk register and the
//! documented boundaries.

pub mod py;
pub mod cell;
pub mod gait;
pub mod kinematics;
pub mod platform;
pub mod hat;
pub mod filedb;
pub mod robot;
pub mod crawler;
#[cfg(feature = "linux")]
pub mod linux;
