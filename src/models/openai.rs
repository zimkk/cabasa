//! Any server with an OpenAI-style `/chat/completions`, such as vLLM, Ollama or llama.cpp.

use super::{LIMIT, failed, go_on, refused, strange};
use crate::http::{Client, Url};
use crate::json::Json;
use crate::model::{Block, Model, ModelError, Price, Reply, Request, Role, Stop, Usage};

/// A model behind a server with the OpenAI chat format.
pub struct OpenAi {
    client: Client,
    url: String,
    key: String,
    model: String,
    price: Option<Price>,
    limit_field: String,
}

impl OpenAi {
    /// `url` is the part before `/chat/completions`, such as `http://localhost:11434/v1`. The key may be empty.
    pub fn new(url: &str, model: &str, key: &str) -> OpenAi {
        OpenAi {
            client: Client::new(),
            url: url.trim_end_matches('/').to_string(),
            key: key.to_string(),
            model: model.to_string(),
            price: None,
            limit_field: "max_tokens".to_string(),
        }
    }

    /// Replaces the HTTP client, as for other timeouts.
    pub fn client(mut self, client: Client) -> OpenAi {
        self.client = client;
        self
    }

    /// Needed for a limit on cost.
    pub fn price(mut self, price: Price) -> OpenAi {
        self.price = Some(price);
        self
    }

    /// The field that limits the answer. Some servers want `max_completion_tokens`.
    pub fn limit_field(mut self, name: &str) -> OpenAi {
        self.limit_field = name.to_string();
        self
    }

    fn body(&self, request: &Request<'_>) -> String {
        let mut messages = Vec::new();
        if !request.system.is_empty() {
            messages.push(Json::object(vec![("role", Json::str("system")), ("content", Json::str(request.system))]));
        }
        for message in request.messages.iter() {
            let mut text = String::new();
            let mut images = Vec::new();
            let mut calls = Vec::new();
            for block in message.blocks.iter() {
                match block {
                    Block::Text(more) => text.push_str(more),
                    Block::Call { id, name, input } => {
                        let input = match input {
                            Ok(input) => input.to_string(),
                            Err(raw) => Json::object(vec![("INVALID_JSON", Json::str(raw))]).to_string(),
                        };
                        let function = vec![("name", Json::str(name)), ("arguments", Json::Str(input))];
                        calls.push(Json::object(vec![
                            ("id", Json::str(id)),
                            ("type", Json::str("function")),
                            ("function", Json::object(function)),
                        ]));
                    }
                    Block::Answer { id, content, is_error } => {
                        let content = if *is_error { format!("ERROR: {}", content) } else { content.clone() };
                        messages.push(Json::object(vec![
                            ("role", Json::str("tool")),
                            ("tool_call_id", Json::str(id)),
                            ("content", Json::Str(content)),
                        ]));
                    }
                    Block::File { media, data } => {
                        let url = Json::Str(format!("data:{};base64,{}", media, data));
                        if media == "application/pdf" {
                            let file = vec![("filename", Json::str("document.pdf")), ("file_data", url)];
                            images.push(Json::object(vec![("type", Json::str("file")), ("file", Json::object(file))]));
                            continue;
                        }
                        images.push(Json::object(vec![
                            ("type", Json::str("image_url")),
                            ("image_url", Json::object(vec![("url", url)])),
                        ]));
                    }
                    Block::Opaque(_) => {}
                }
            }
            if text.is_empty() && calls.is_empty() && images.is_empty() {
                continue;
            }
            let role = if message.role == Role::User { "user" } else { "assistant" };
            let content = if images.is_empty() {
                Json::Str(text)
            } else {
                images.insert(0, Json::object(vec![("type", Json::str("text")), ("text", Json::Str(text))]));
                Json::Array(images)
            };
            let mut fields = vec![("role", Json::str(role)), ("content", content)];
            if !calls.is_empty() {
                fields.push(("tool_calls", Json::Array(calls)));
            }
            messages.push(Json::object(fields));
        }

        let mut fields = vec![
            ("model", Json::str(&self.model)),
            ("stream", Json::Bool(true)),
            ("stream_options", Json::object(vec![("include_usage", Json::Bool(true))])),
            (self.limit_field.as_str(), Json::from_u64(request.max_tokens)),
            ("messages", Json::Array(messages)),
        ];
        if !request.tools.is_empty() {
            let mut tools = Vec::new();
            for tool in request.tools.iter() {
                let function = vec![
                    ("name", Json::str(&tool.name)),
                    ("description", Json::str(&tool.description)),
                    ("parameters", tool.schema.clone()),
                ];
                tools.push(Json::object(vec![("type", Json::str("function")), ("function", Json::object(function))]));
            }
            fields.push(("tools", Json::Array(tools)));
        }
        if let Some(schema) = request.output {
            let inner = vec![("name", Json::str("answer")), ("schema", schema.clone()), ("strict", Json::Bool(true))];
            let format = vec![("type", Json::str("json_schema")), ("json_schema", Json::object(inner))];
            fields.push(("response_format", Json::object(format)));
        }
        Json::object(fields).to_string()
    }
}

struct Call {
    index: u64,
    id: String,
    name: String,
    input: String,
}

struct Reading {
    text: String,
    calls: Vec<Call>,
    reason: String,
    usage: Usage,
    error: Option<ModelError>,
}

impl Reading {
    fn event(&mut self, event: &Json, on_text: &mut dyn FnMut(&str) -> bool) -> bool {
        if let Some(error) = event.get("error") {
            self.error = Some(strange(error.text("message")));
            return false;
        }
        if let Some(usage) = event.get("usage") {
            let cached = usage.at("prompt_tokens_details.cached_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
            if usage.get("prompt_tokens").is_some() {
                self.usage.input = usage.count("prompt_tokens").saturating_sub(cached);
                self.usage.cache_read = cached;
                self.usage.output = usage.count("completion_tokens");
            }
        }
        let choice = match event.get("choices").and_then(|all| all.as_array()).and_then(|all| all.first()) {
            Some(choice) => choice,
            None => return true,
        };
        if !choice.text("finish_reason").is_empty() {
            self.reason = choice.text("finish_reason").to_string();
        }
        let delta = match choice.get("delta") {
            Some(delta) => delta,
            None => return true,
        };
        let text = delta.text("content");
        if !text.is_empty() {
            self.text.push_str(text);
            on_text(text);
        }
        if let Some(Json::Array(calls)) = delta.get("tool_calls") {
            for call in calls.iter() {
                let index = call.count("index");
                let at = match self.calls.iter().position(|known| known.index == index) {
                    Some(at) => at,
                    None => {
                        self.calls.push(Call {
                            index: index,
                            id: String::new(),
                            name: String::new(),
                            input: String::new(),
                        });
                        self.calls.len() - 1
                    }
                };
                let known = &mut self.calls[at];
                if known.id.is_empty() {
                    known.id = call.text("id").to_string();
                }
                if let Some(function) = call.get("function") {
                    known.name.push_str(function.text("name"));
                    known.input.push_str(function.text("arguments"));
                }
            }
        }
        true
    }
}

impl Model for OpenAi {
    fn name(&self) -> String {
        self.model.clone()
    }

    fn provider(&self) -> String {
        if self.url.contains("//api.openai.com") { "openai" } else { "openai_compatible" }.to_string()
    }

    fn price(&self, _: u64) -> Option<Price> {
        self.price
    }

    fn send(&self, request: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        let url = Url::parse(&format!("{}/chat/completions", self.url)).map_err(failed)?;
        let bearer = format!("Bearer {}", self.key);
        let mut headers = vec![("Content-Type", "application/json"), ("Accept", "text/event-stream")];
        if !self.key.is_empty() {
            headers.push(("Authorization", bearer.as_str()));
        }
        let body = self.body(request);
        let mut response = self.client.request("POST", &url, &headers, &body).map_err(failed)?;
        if response.status != 200 {
            return Err(refused(&mut response));
        }
        let mut reading = Reading {
            text: String::new(),
            calls: Vec::new(),
            reason: String::new(),
            usage: Usage::default(),
            error: None,
        };
        let mut is_garbled = false;
        response
            .events(LIMIT, |data| {
                if data.trim() == "[DONE]" {
                    return Ok(false);
                }
                match Json::parse(data) {
                    Ok(event) => go_on(reading.event(&event, on_text), on_text),
                    Err(_) => {
                        is_garbled = true;
                        Ok(false)
                    }
                }
            })
            .map_err(failed)?;
        if let Some(error) = reading.error {
            return Err(error);
        }
        if is_garbled || reading.reason.is_empty() {
            return Err(strange("the model's answer broke off"));
        }

        let mut blocks = Vec::new();
        if !reading.text.is_empty() {
            blocks.push(Block::Text(reading.text));
        }
        let has_calls = !reading.calls.is_empty();
        for (i, call) in reading.calls.into_iter().enumerate() {
            let input = if call.input.trim().is_empty() {
                Ok(Json::Object(Vec::new()))
            } else {
                Json::parse(&call.input).map_err(|_| call.input.clone())
            };
            // Some servers give no ids, and a call needs one to be answered.
            let id = if call.id.is_empty() { format!("call_{}_{}", request.messages.len(), i) } else { call.id };
            blocks.push(Block::Call { id: id, name: call.name, input: input });
        }
        let stop = match reading.reason.as_str() {
            "tool_calls" | "function_call" => Stop::Tools,
            // Some servers say `stop` even when they ask for tools.
            "stop" => {
                if has_calls {
                    Stop::Tools
                } else {
                    Stop::End
                }
            }
            "length" => Stop::Length,
            "content_filter" => Stop::Refusal,
            other => Stop::Other(other.to_string()),
        };
        Ok(Reply { blocks: blocks, stop: stop, usage: reading.usage })
    }
}
