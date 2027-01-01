//! A tool call an agent's MCP connection hands the UI thread, and a
//! change waiting for the user's OK.

use std::sync::mpsc::Sender;

use agents::mcp::ToolAnswer;
use serde_json::Value;

/// A tool call from a connection, for the UI thread.
pub struct ToolRequest {
    /// The chat whose agent asked, when a chat's did.
    pub chat: Option<String>,
    pub tool: String,
    pub args: Value,
    pub reply: Sender<ToolAnswer>,
}

/// A change an agent asked for, waiting for the user's OK.
pub struct Approval {
    pub id: uuid::Uuid,
    pub tab: uuid::Uuid,
    pub review: Review,
    pub always_ask: bool,
    pub chat: Option<String>,
    /// What it does, as a line of script.
    pub summary: String,
    pub request: ToolRequest,
}

/// Only Ready may commit a preview. An unsupported operation still
/// requires a separate, explicit permission to run without one.
pub enum Review {
    Uninspected,
    Working,
    Ready(Vec<String>),
    Incomplete(Vec<String>),
    Stale(String),
    Unavailable(String),
}
