//! modelkeeper-registry: a registry and pull-through cache for Ollama models.
//!
//! The program is in main.rs. The web GUI uses this library for the types of the admin API and
//! the rules for names and keys, so both sides cannot drift apart.

pub mod access;
pub mod admin;
pub mod auth;
pub mod cache;
pub mod config;
pub mod events;
pub mod jobs;
pub mod metrics;
pub mod names;
pub mod registry;
pub mod state;
pub mod store;
pub mod uploads;

/// The release, baked in by the Dockerfile.
pub const VERSION: &str = match option_env!("APP_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
