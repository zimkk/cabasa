//! What a language model is to an agent, whoever serves it.

use std::fmt;

use crate::json::Json;

/// A piece of a message.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Text(String),
    /// The model asks for a tool. `input` is `Err` with the raw text if that isn't valid JSON.
    Call {
        id: String,
        name: String,
        input: Result<Json, String>,
    },
    /// A tool's result.
    Answer {
        id: String,
        content: String,
        is_error: bool,
    },
    /// A picture or a document. `data` is in base64, and `media` says what it is, such as `image/png`.
    File {
        media: String,
        data: String,
    },
    /// Something that only the provider understands, such as reasoning. It goes back unchanged.
    Opaque(Json),
}

/// Who said something. Tool results count as the user's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Role {
    User,
    Assistant,
}

/// One turn of a conversation.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub blocks: Vec<Block>,
}

impl Message {
    /// Something that a person said.
    pub fn user(text: &str) -> Message {
        Message { role: Role::User, blocks: vec![Block::Text(text.to_string())] }
    }
}

/// A tool as the model sees it.
#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub schema: Json,
}

/// What a provider has to send.
#[non_exhaustive]
pub struct Request<'a> {
    pub system: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [ToolSpec],
    /// The provider stops the answer at this many tokens.
    pub max_tokens: u64,
    /// The JSON Schema that the last answer has to fit.
    pub output: Option<&'a Json>,
}

/// The tokens of one request.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    /// Tokens read at the full price.
    pub input: u64,
    pub output: u64,
    /// Tokens read from the cache.
    pub cache_read: u64,
    /// Tokens read and also put into the cache.
    pub cache_write: u64,
    /// What the provider charges beside the tokens, as for searches, in millionths of a dollar.
    pub fees: u64,
}

impl Usage {
    /// All tokens, whatever they cost.
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output).saturating_add(self.cache_read).saturating_add(self.cache_write)
    }
}

/// Why an answer ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// The answer is complete.
    End,
    /// The model waits for its tools' results. Only then may they run.
    Tools,
    /// `max_tokens` cut the answer off.
    Length,
    /// The provider paused a long turn, which goes on if the messages are sent again.
    Pause,
    /// The model or its provider declined.
    Refusal,
    /// Anything else, in the provider's words. The run stops.
    Other(String),
}

/// A whole answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub blocks: Vec<Block>,
    pub stop: Stop,
    /// Leave it at 0 if the server gives no count. Then all that was held for the request counts.
    pub usage: Usage,
}

/// Why there is no answer.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelError {
    pub message: String,
    /// Whether the same request may work later.
    pub is_temporary: bool,
    /// How long the provider asked to wait.
    pub wait_seconds: Option<u64>,
    /// Whether the provider may charge for it, as when an answer broke off halfway. The run then counts all
    /// that it had set aside for the request.
    pub may_cost: bool,
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

/// Millionths of a dollar for each million tokens. So a price of $4 is 4,000,000.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Price {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Price {
    /// In millionths of a dollar, rounded up.
    pub fn of(&self, usage: &Usage) -> u64 {
        let total = usage.input as u128 * self.input as u128
            + usage.output as u128 * self.output as u128
            + usage.cache_read as u128 * self.cache_read as u128
            + usage.cache_write as u128 * self.cache_write as u128;
        let cost = total.div_ceil(1_000_000) + usage.fees as u128;
        if cost > u64::MAX as u128 { u64::MAX } else { cost as u64 }
    }
}

/// Implement this to add a provider.
pub trait Model: Send + Sync {
    /// For the journal and messages.
    fn name(&self) -> String;

    /// Who serves it, for traces, such as `anthropic`.
    fn provider(&self) -> String {
        "unknown".to_string()
    }

    /// What a request costs that reads so many tokens. Needed only for an agent with a limit on cost.
    fn price(&self, context: u64) -> Option<Price>;

    /// The most that the provider's own tools can add to one request, such as searches. It is held beforehand.
    fn extra(&self) -> Usage {
        Usage::default()
    }

    /// Sends one request, and calls `on_text` with the answer's text as it comes. Call it with empty text for
    /// any other sign of life. Once it gives `false`, nobody wants the answer, so close the connection and give
    /// an error with `may_cost`.
    fn send(&self, request: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError>;
}
