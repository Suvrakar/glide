//! MCP server for Glide: an rmcp stdio server whose tools forward to a
//! desktop worker serving screenshot and input jobs.
mod server;
#[cfg(test)]
mod testkit;
mod worker;

pub use server::{serve_stdio, GlideServer};
pub use worker::{Desktop, Job, Shot, WorkerConfig, WorkerHandle};
