//! Rust port of the SunFounder PiCrawler motion library (`picrawler` 2.1.4)
//! and the parts of `robot_hat` 2.5.x it drives the servos with.
//!
//! The port matches the Python code exactly, quirks included; see
//! `rust/PLAN.md` for the parity contract, the quirk register and the
//! documented boundaries.

pub mod cell;
pub mod crawler;
pub mod filedb;
pub mod gait;
pub mod hat;
pub mod kinematics;
#[cfg(feature = "linux")]
pub mod linux;
pub mod platform;
pub mod py;
pub mod robot;
