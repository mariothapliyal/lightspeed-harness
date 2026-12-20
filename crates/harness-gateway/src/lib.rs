//! Access to the hub over a shared, allowlisted tool registry. Customers see
//! the customer tools; a staff credential also sees the product tools.

mod product_tools;
mod registry;

pub mod discovery;
pub mod http;
pub mod mcp;

pub use registry::{call, has_tool, registered, tools, tools_for, CallError, Identity};

const MAX_REQUEST_BYTES: u64 = 16 * 1024 * 1024;
