//! Customer access to the hub over a shared, allowlisted tool registry.

mod registry;

pub mod http;
pub mod mcp;

pub use registry::{call, has_tool, tools, CallError, Identity};

const MAX_REQUEST_BYTES: u64 = 16 * 1024 * 1024;
