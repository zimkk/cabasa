//! Claude, through Anthropic's Messages API.

use super::{LIMIT, failed, go_on, refused, strange};
use crate::http::{Client, Url};
use crate::json::Json;
use crate::model::{Block, Model, ModelError, Price, Reply, Request, Role, Stop, Usage};

/// A Claude model behind Anthropic's API.
pub struct Anthropic {
    client: Client,
    url: String,
    key: String,
    model: String,
    effort: String,
    price: Option<Price>,
    has_fallbacks: bool,
    searches: u64,
    is_fast: bool,
    is_cached_long: bool,
}

/// $10 for 1,000 searches, in millionths of a dollar for one.
const SEARCH_FEE: u64 = 10_000;

fn known_price(model: &str, context: u64) -> Option<Price> {
    // Dollars per million tokens, from Anthropic's price list in December 2026. A cache write costs 1.25
    // times the input, or twice that much if it is kept for an hour.
    let (input, output, cache_read) = match model {
        "claude-fable-5-2" => (8_000_000, 40_000_000, 200_000),
        "claude-opus-5-6" | "claude-opus-5-5" => (4_000_000, 20_000_000, 200_000),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => (2_000_000, 10_000_000, 100_000),
        "claude-haiku-5-5" if context > 100_000 => (500_000, 2_500_000, 50_000),
        "claude-haiku-5-5" => (100_000, 500_000, 10_000),
        _ => return None,
    };
    Some(Price { input: input, output: output, cache_read: cache_read, cache_write: input / 4 * 5 })
}

impl Anthropic {
    /// Takes a model such as `claude-opus-5-6`, and an API key.
    pub fn new(model: &str, key: &str) -> Anthropic {
        Anthropic {
            client: Client::new(),
            url: "https://api.anthropic.com".to_string(),
            key: key.to_string(),
            model: model.to_string(),
            effort: String::new(),
            price: None,
            is_fast: false,
            is_cached_long: false,
            has_fallbacks: true,
            searches: 0,
        }
    }

    /// Takes the key from `ANTHROPIC_API_KEY`, and another server from `ANTHROPIC_BASE_URL`.
    pub fn from_env(model: &str) -> Result<Anthropic, String> {
        let key = std::env::var("ANTHROPIC_API_KEY")
            .ok()
            .filter(|key| !key.is_empty())
            .ok_or("ANTHROPIC_API_KEY isn't set. Keys are at https://platform.claude.com".to_string())?;
        let mut made = Anthropic::new(model, &key);
        if let Ok(url) = std::env::var("ANTHROPIC_BASE_URL") {
            made = made.url(&url);
        }
        Ok(made)
    }

    /// A gateway to send requests to. It gets the key.
    pub fn url(mut self, url: &str) -> Anthropic {
        self.url = url.trim_end_matches('/').to_string();
        self
    }

    /// Replaces the HTTP client, as for other timeouts.
    pub fn client(mut self, client: Client) -> Anthropic {
        self.client = client;
        self
    }

    /// `low`, `medium`, `high`, `xhigh` or `max`. Unless this is set, the model's own default holds.
    pub fn effort(mut self, effort: &str) -> Anthropic {
        self.effort = effort.to_string();
        self
    }

    /// Needed for a limit on cost with a model that Cabasa has no price for.
    pub fn price(mut self, price: Price) -> Anthropic {
        self.price = Some(price);
        self
    }

    /// Whether another Claude model may answer where this one declines. It is on by default, and uses a
    /// beta feature that some gateways lack.
    pub fn fallbacks(mut self, is_on: bool) -> Anthropic {
        self.has_fallbacks = is_on;
        self
    }

    /// Fast mode: up to 2.5 times as many tokens a second, for twice the price. Only some models have it, such as
    /// `claude-opus-5-5` and `claude-fable-5-2`, and others refuse the request.
    pub fn fast(mut self) -> Anthropic {
        self.is_fast = true;
        self
    }

    /// Keeps what was read in the provider's cache for an hour after each request, and not for five minutes. That
    /// costs twice the input's price to write, and not 1.25 times. It pays off where people often answer later than
    /// five minutes.
    pub fn cache_for_an_hour(mut self) -> Anthropic {
        self.is_cached_long = true;
        self
    }

    /// Lets the model search the web, at most so many times in one request. Anthropic does the searches, so no
    /// policy sees them, and the journal has them only as a part of the answer. Each costs a cent.
    pub fn web_search(mut self, most: u64) -> Anthropic {
        self.searches = most;
        self
    }

    fn body(&self, request: &Request<'_>) -> String {
        let mut out = String::with_capacity(4096);
        out.push_str("{\"model\":");
        crate::json::write_str(&self.model, &mut out);
        out.push_str(&format!(",\"max_tokens\":{},\"stream\":true", request.max_tokens));
        // Two places are marked for the cache. This one moves along with the conversation, so that each request reads
        // the one before from the cache. The other is after the tools and instructions, which all runs share.
        let mark = if self.is_cached_long {
            ",\"cache_control\":{\"type\":\"ephemeral\",\"ttl\":\"1h\"}"
        } else {
            ",\"cache_control\":{\"type\":\"ephemeral\"}"
        };
        out.push_str(mark);
        if self.is_fast {
            out.push_str(",\"speed\":\"fast\"");
        }
        if self.has_fallbacks {
            out.push_str(",\"fallbacks\":\"default\"");
        }
        let mut output = Vec::new();
        if !self.effort.is_empty() {
            output.push(("effort", Json::str(&self.effort)));
        }
        if let Some(schema) = request.output {
            output.push(("format", Json::object(vec![("type", Json::str("json_schema")), ("schema", schema.clone())])));
        }
        if !output.is_empty() {
            out.push_str(",\"output_config\":");
            Json::object(output).write(&mut out);
        }
        if !request.system.is_empty() {
            out.push_str(",\"system\":[{\"type\":\"text\",\"text\":");
            crate::json::write_str(request.system, &mut out);
            out.push_str(mark);
            out.push_str("}]");
        }
        if self.searches > 0 || !request.tools.is_empty() {
            out.push_str(",\"tools\":[");
            if self.searches > 0 {
                // Called directly, since a program that filters results would hide from the journal what was read.
                out.push_str(&format!(
                    "{{\"type\":\"web_search_20260318\",\"name\":\"web_search\",\"max_uses\":{},\"allowed_callers\":[\"direct\"]}}",
                    self.searches
                ));
            }
            for (i, tool) in request.tools.iter().enumerate() {
                if i > 0 || self.searches > 0 {
                    out.push(',');
                }
                out.push_str("{\"name\":");
                crate::json::write_str(&tool.name, &mut out);
                out.push_str(",\"description\":");
                crate::json::write_str(&tool.description, &mut out);
                out.push_str(",\"eager_input_streaming\":true,\"input_schema\":");
                tool.schema.write(&mut out);
                if request.system.is_empty() && i + 1 == request.tools.len() {
                    out.push_str(mark);
                }
                out.push('}');
            }
            out.push(']');
        }
        out.push_str(",\"messages\":[");
        for (i, message) in request.messages.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(match message.role {
                Role::User => "{\"role\":\"user\",\"content\":[",
                Role::Assistant => "{\"role\":\"assistant\",\"content\":[",
            });
            for (j, block) in message.blocks.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                write_block(block, &mut out);
            }
            out.push_str("]}");
        }
        out.push_str("]}");
        out
    }
}

fn write_block(block: &Block, out: &mut String) {
    match block {
        Block::Text(text) => {
            out.push_str("{\"type\":\"text\",\"text\":");
            crate::json::write_str(text, out);
            out.push('}');
        }
        Block::Call { id, name, input } => {
            out.push_str("{\"type\":\"tool_use\",\"id\":");
            crate::json::write_str(id, out);
            out.push_str(",\"name\":");
            crate::json::write_str(name, out);
            out.push_str(",\"input\":");
            match input {
                Ok(input) => input.write(out),
                Err(raw) => Json::object(vec![("INVALID_JSON", Json::str(raw))]).write(out),
            }
            out.push('}');
        }
        Block::Answer { id, content, is_error } => {
            out.push_str("{\"type\":\"tool_result\",\"tool_use_id\":");
            crate::json::write_str(id, out);
            out.push_str(",\"content\":");
            crate::json::write_str(content, out);
            out.push_str(if *is_error { ",\"is_error\":true}" } else { "}" });
        }
        Block::File { media, data } => {
            let kind = if media == "application/pdf" { "document" } else { "image" };
            out.push_str(&format!("{{\"type\":\"{}\",", kind));
            out.push_str("\"source\":{\"type\":\"base64\",\"media_type\":");
            crate::json::write_str(media, out);
            out.push_str(",\"data\":");
            crate::json::write_str(data, out);
            out.push_str("}}");
        }
        Block::Opaque(json) => json.write(out),
    }
}

/// A block of the answer while it comes in.
struct Partial {
    index: u64,
    start: Json,
    /// The deltas of its main field: `text`, `thinking` or the tool's input.
    text: String,
    signature: String,
}

impl Partial {
    fn finish(self) -> Block {
        match self.start.text("type") {
            "text" if !matches!(self.start.get("citations"), Some(Json::Array(_))) => Block::Text(self.text),
            "tool_use" => {
                let input = if self.text.trim().is_empty() {
                    Ok(self.start.get("input").cloned().unwrap_or(Json::Object(Vec::new())))
                } else {
                    Json::parse(&self.text).map_err(|_| self.text.clone())
                };
                Block::Call {
                    id: self.start.text("id").to_string(),
                    name: self.start.text("name").to_string(),
                    input: input,
                }
            }
            "server_tool_use" => {
                let mut json = self.start;
                if let Ok(input) = Json::parse(&self.text) {
                    json.set("input", input);
                }
                if json.get("input").is_none() {
                    json.set("input", Json::Object(Vec::new()));
                }
                Block::Opaque(json)
            }
            kind => {
                let field = if kind == "thinking" { "thinking" } else { "text" };
                let mut json = self.start.clone();
                if json.get(field).is_some() {
                    json.set(field, Json::Str(self.text));
                }
                if !self.signature.is_empty() {
                    json.set("signature", Json::Str(self.signature));
                }
                Block::Opaque(json)
            }
        }
    }
}

struct Reading {
    open: Vec<Partial>,
    done: Vec<Block>,
    stop: Option<Stop>,
    usage: Usage,
    is_complete: bool,
    error: Option<ModelError>,
}

impl Reading {
    fn count(&mut self, usage: &Json) {
        // Each report has totals so far, and may leave out a field.
        for (name, slot) in [
            ("input_tokens", &mut self.usage.input),
            ("output_tokens", &mut self.usage.output),
            ("cache_read_input_tokens", &mut self.usage.cache_read),
            ("cache_creation_input_tokens", &mut self.usage.cache_write),
        ] {
            if let Some(value) = usage.get(name).and_then(|value| value.as_u64()) {
                *slot = value;
            }
        }
        if let Some(count) = usage.at("server_tool_use.web_search_requests").and_then(|count| count.as_u64()) {
            self.usage.fees = count * SEARCH_FEE;
        }
    }

    /// Takes one event, and says whether more are wanted.
    fn event(&mut self, event: &Json, on_text: &mut dyn FnMut(&str) -> bool) -> bool {
        match event.text("type") {
            "message_start" => {
                if let Some(usage) = event.at("message.usage") {
                    self.count(usage);
                }
            }
            "content_block_start" => {
                let start = event.get("content_block").cloned().unwrap_or(Json::Null);
                let text = if start.text("type") == "thinking" { start.text("thinking") } else { start.text("text") };
                let text = text.to_string();
                self.open.push(Partial {
                    index: event.count("index"),
                    start: start,
                    text: text,
                    signature: String::new(),
                });
            }
            "content_block_delta" => {
                let index = event.count("index");
                let delta = match event.get("delta") {
                    Some(delta) => delta,
                    None => return true,
                };
                for partial in self.open.iter_mut() {
                    if partial.index != index {
                        continue;
                    }
                    match delta.text("type") {
                        "text_delta" => {
                            partial.text.push_str(delta.text("text"));
                            on_text(delta.text("text"));
                        }
                        "input_json_delta" => partial.text.push_str(delta.text("partial_json")),
                        "thinking_delta" => partial.text.push_str(delta.text("thinking")),
                        "signature_delta" => partial.signature.push_str(delta.text("signature")),
                        "citations_delta" => {
                            let mut all = match partial.start.get("citations") {
                                Some(Json::Array(all)) => all.clone(),
                                _ => Vec::new(),
                            };
                            all.push(delta.get("citation").cloned().unwrap_or(Json::Null));
                            partial.start.set("citations", Json::Array(all));
                        }
                        _ => {}
                    }
                }
            }
            "content_block_stop" => {
                let index = event.count("index");
                if let Some(at) = self.open.iter().position(|partial| partial.index == index) {
                    let partial = self.open.remove(at);
                    self.done.push(partial.finish());
                }
            }
            "message_delta" => {
                if let Some(usage) = event.get("usage") {
                    self.count(usage);
                }
                if let Some(reason) = event.at("delta.stop_reason").and_then(|reason| reason.as_str()) {
                    self.stop = Some(match reason {
                        "end_turn" | "stop_sequence" => Stop::End,
                        "tool_use" => Stop::Tools,
                        "max_tokens" => Stop::Length,
                        "pause_turn" => Stop::Pause,
                        "refusal" => Stop::Refusal,
                        other => Stop::Other(other.to_string()),
                    });
                }
            }
            "message_stop" => {
                self.is_complete = true;
                return false;
            }
            "error" => {
                let kind = event.at("error.type").and_then(|kind| kind.as_str()).unwrap_or("error");
                let why = event.at("error.message").and_then(|why| why.as_str()).unwrap_or("no reason given");
                self.error = Some(ModelError {
                    message: format!("{}: {}", kind, why),
                    is_temporary: kind == "overloaded_error" || kind == "api_error" || kind == "rate_limit_error",
                    wait_seconds: None,
                    may_cost: true,
                });
                return false;
            }
            _ => {}
        }
        true
    }
}

impl Model for Anthropic {
    fn name(&self) -> String {
        self.model.clone()
    }

    fn provider(&self) -> String {
        "anthropic".to_string()
    }

    fn extra(&self) -> Usage {
        // What a search finds counts as input, and only the provider sees how much that is.
        Usage { input: self.searches * 25_000, fees: self.searches * SEARCH_FEE, ..Usage::default() }
    }

    fn price(&self, context: u64) -> Option<Price> {
        if self.price.is_some() {
            return self.price;
        }
        let mut price = known_price(&self.model, context)?;
        if self.is_cached_long {
            price.cache_write = 2 * price.input;
        }
        if self.is_fast {
            price = Price {
                input: 2 * price.input,
                output: 2 * price.output,
                cache_read: 2 * price.cache_read,
                cache_write: 2 * price.cache_write,
            };
        }
        Some(price)
    }

    fn send(&self, request: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        let url = Url::parse(&format!("{}/v1/messages", self.url)).map_err(failed)?;
        let mut headers = vec![
            ("Content-Type", "application/json"),
            ("Accept", "text/event-stream"),
            ("x-api-key", self.key.as_str()),
            ("anthropic-version", "2026-10-21"),
        ];
        if self.has_fallbacks {
            headers.push(("anthropic-beta", "server-side-fallback-2026-07-01"));
        }
        let body = self.body(request);
        let mut response = self.client.request("POST", &url, &headers, &body).map_err(failed)?;
        if response.status != 200 {
            return Err(refused(&mut response));
        }
        let mut reading = Reading {
            open: Vec::new(),
            done: Vec::new(),
            stop: None,
            usage: Usage::default(),
            is_complete: false,
            error: None,
        };
        let mut is_garbled = false;
        response
            .events(LIMIT, |data| match Json::parse(data) {
                Ok(event) => go_on(reading.event(&event, on_text), on_text),
                Err(_) => {
                    is_garbled = true;
                    Ok(false)
                }
            })
            .map_err(failed)?;
        if let Some(error) = reading.error {
            return Err(error);
        }
        if is_garbled || !reading.is_complete || !reading.open.is_empty() {
            return Err(strange("the model's answer broke off"));
        }
        match reading.stop {
            Some(stop) => Ok(Reply { blocks: reading.done, stop: stop, usage: reading.usage }),
            None => Err(strange("the model's answer has no stop reason")),
        }
    }
}
