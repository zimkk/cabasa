//! Cabasa builds agents whose limits and approvals hold. See README.md and docs/guide.md.
//!
//! The code here is in the common part of Rust and Rattle's Rust dialect, so both compilers can take it.

pub mod agent;
pub mod attachment;
mod base64;
pub mod budget;
#[cfg(feature = "process")]
pub mod commands;
pub mod files;
pub mod http;
pub mod journal;
pub mod json;
mod lock;
pub mod mcp;
pub mod model;
pub mod models;
mod oauth;
pub use oauth::login;
pub mod policy;
#[cfg(feature = "process")]
mod process;
pub mod review;
pub mod schema;
pub mod sha256;
pub mod state;
pub mod terminal;
#[cfg(feature = "tls")]
mod tls;
pub mod tool;
pub mod trace;

pub use agent::{Agent, Answer, Event, Limits, Outcome, Run, Status, Stopper};
pub use attachment::Attachment;
pub use budget::Budget;
pub use cabasa_kernel::Stage;
pub use journal::Journal;
pub use json::Json;
pub use mcp::Mcp;
pub use model::{Model, Price};
pub use models::{Anthropic, Backup, OpenAi, Script};
pub use policy::{Decision, Policy};
pub use state::Call;
pub use tool::{Effect, Tool};
