//! The providers that come with Cabasa.

mod anthropic;
mod backup;
mod openai;
mod script;

pub use anthropic::Anthropic;
pub use backup::Backup;
pub use openai::OpenAi;
pub use script::Script;

use crate::http::{HttpError, Response};
use crate::json::Json;
use crate::model::ModelError;

/// The longest event or body that a provider may send.
const LIMIT: usize = 32 * 1024 * 1024;

fn failed(error: HttpError) -> ModelError {
    let is_temporary = matches!(error, HttpError::Connect(_) | HttpError::Io(_));
    let may_cost = matches!(error, HttpError::Io(_) | HttpError::Protocol(_) | HttpError::Stopped);
    ModelError { message: error.to_string(), is_temporary: is_temporary, wait_seconds: None, may_cost: may_cost }
}

/// Whether to read the next event: only if the answer isn't over, and its reader still wants it.
fn go_on(is_open: bool, on_text: &mut dyn FnMut(&str) -> bool) -> Result<bool, HttpError> {
    if is_open && !on_text("") { Err(HttpError::Stopped) } else { Ok(is_open) }
}

fn strange(message: &str) -> ModelError {
    ModelError { message: message.to_string(), is_temporary: true, wait_seconds: None, may_cost: true }
}

/// The error in an answer that isn't a success.
fn refused(response: &mut Response<'_>) -> ModelError {
    let status = response.status;
    let wait = response.header("retry-after").and_then(|text| text.parse::<u64>().ok());
    let body = response.body(LIMIT).unwrap_or(String::new());
    let detail = match Json::parse(&body) {
        Ok(json) => match json.at("error.message").and_then(|text| text.as_str()) {
            Some(text) => text.to_string(),
            None => String::new(),
        },
        Err(_) => String::new(),
    };
    ModelError {
        message: format!("HTTP {}: {}", status, if detail.is_empty() { "no reason given" } else { &detail }),
        is_temporary: status == 408 || status == 409 || status == 429 || status >= 500,
        wait_seconds: wait,
        may_cost: false,
    }
}
