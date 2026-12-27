//! Cabasa builds agents whose limits and approvals hold. See README.md and docs/guide.md.
//!
//! The code here is in the common part of Rust and Rattle's Rust dialect, so both compilers can take it.

pub mod agent;
pub mod files;
pub mod http;
pub mod journal;
pub mod json;
mod lock;
pub mod mcp;
pub mod model;
pub mod models;
pub mod policy;
#[cfg(feature = "process")]
mod process;
pub mod review;
pub mod schema;
pub mod sha256;
pub mod state;
#[cfg(feature = "tls")]
mod tls;
pub mod tool;

pub use agent::{Agent, Answer, Event, Limits, Outcome, Run, Status, Stopper};
pub use cabasa_kernel::Stage;
pub use journal::Journal;
pub use json::Json;
pub use mcp::Mcp;
pub use model::{Model, Price};
pub use models::{Anthropic, OpenAi, Script};
pub use policy::Policy;
pub use state::Call;
pub use tool::{Effect, Tool};
