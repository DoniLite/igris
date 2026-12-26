//! The Igris daemon: a user-level process serving the loopback HTTP API.
//! It binds 127.0.0.1 only, checks the `Host` header against DNS
//! rebinding, and requires a bearer token on every endpoint but health.
//! Runtime files live in `daemon/` next to the registry.

mod api;
pub mod client;
mod groups;
pub mod jobs;
pub mod kits;
pub mod lifecycle;
pub mod peer;
pub mod runtime;
pub mod server;
pub mod tasks;
mod workspace;

pub use workspace::activity_log;
