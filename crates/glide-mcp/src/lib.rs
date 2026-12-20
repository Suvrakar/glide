//! MCP server for Glide: a desktop worker serving screenshot and input jobs.
mod worker;

pub use worker::{Desktop, Job, Shot, WorkerConfig, WorkerHandle};
