//! Turns journals into traces for OpenTelemetry, by its conventions for generative AI.
//!
//! A trace is made from the journal, after the run or while it goes on. So it costs a run nothing, and also covers
//! one that crashed. It has names, times, tokens and results, but no text of the model, the tools or the
//! user. Only a provider's error message is in it.

use crate::journal::{Journal, Record};
use crate::json::Json;

fn attribute(name: &str, value: Json) -> Json {
    let kind = match &value {
        Json::Int(number) => ("intValue", Json::Str(number.to_string())),
        Json::Float(_) => ("doubleValue", value),
        Json::Bool(_) => ("boolValue", value),
        _ => ("stringValue", value),
    };
    Json::object(vec![("key", Json::str(name)), ("value", Json::object(vec![kind]))])
}

struct Spans {
    trace: String,
    agent: String,
    provider: String,
    model: String,
    all: Vec<Json>,
}

impl Spans {
    /// `from` and `to` are in milliseconds. `error` is empty if all went well.
    fn add(&mut self, id: &str, parent: &str, name: &str, times: (u64, u64), error: &str, attributes: Vec<Json>) {
        let kind = if name.starts_with("chat ") { 3 } else { 1 };
        let mut attributes = attributes;
        attributes.push(attribute("gen_ai.agent.name", Json::str(&self.agent)));
        attributes.push(attribute("gen_ai.conversation.id", Json::str(&self.trace)));
        let mut status = Vec::new();
        if !error.is_empty() {
            attributes.push(attribute("error.type", Json::str(error)));
            status.push(("code", Json::Int(2)));
        }
        let mut span = vec![("traceId", Json::str(&self.trace)), ("spanId", Json::str(id))];
        if !parent.is_empty() {
            span.push(("parentSpanId", Json::str(parent)));
        }
        span.push(("name", Json::str(name)));
        span.push(("kind", Json::Int(kind)));
        span.push(("startTimeUnixNano", Json::Str(format!("{}000000", times.0))));
        span.push(("endTimeUnixNano", Json::Str(format!("{}000000", times.1))));
        span.push(("attributes", Json::Array(attributes)));
        span.push(("status", Json::object(status)));
        self.all.push(Json::object(span));
    }
}

/// The first 16 digits of a record's hash, as the id of what began with it.
fn id_of(record: &Record) -> &str {
    record.hash.get(..16).unwrap_or("0000000000000001")
}

fn last<'a>(records: &'a [Record], kinds: &[&str], call: &str) -> Option<&'a Record> {
    records
        .iter()
        .rev()
        .find(|record| kinds.contains(&record.kind.as_str()) && (call.is_empty() || record.data.text("call") == call))
}

fn collect(path: &str, key: &str, spans: &mut Spans, parent: &str) -> Result<(), String> {
    let records = Journal::read(path, key)?;
    let (first, end) = match (records.first(), records.last()) {
        (Some(first), Some(end)) => (first, end),
        _ => return Ok(()),
    };
    if spans.trace.is_empty() {
        spans.trace = first.hash.get(..32).unwrap_or("").to_string();
    }
    spans.agent = first.data.text("agent").to_string();
    spans.model = first.data.text("model").to_string();
    spans.provider = match first.data.text("provider") {
        "" => "unknown".to_string(),
        name => name.to_string(),
    };
    let root = id_of(first).to_string();
    let how = last(&records, &["end"], "").map(|record| record.data.text("status")).unwrap_or("unfinished");
    let error = if how.starts_with("stopped") || how == "unfinished" { how } else { "" };
    let name = format!("invoke_agent {}", spans.agent);
    let about = vec![
        attribute("gen_ai.operation.name", Json::str("invoke_agent")),
        attribute("gen_ai.provider.name", Json::str(&spans.provider)),
        attribute("gen_ai.request.model", Json::str(&spans.model)),
        attribute("cabasa.status", Json::str(how)),
    ];
    spans.add(&root, parent, &name, (first.time, end.time), error, about);

    for (i, record) in records.iter().enumerate() {
        let (before, data) = (&records[..i], &record.data);
        match record.kind.as_str() {
            "reply" | "shorten" | "fail" => {
                let begun = match last(before, &["turn"], "") {
                    Some(begun) => begun,
                    None => continue,
                };
                let mut about = vec![
                    attribute("gen_ai.operation.name", Json::str("chat")),
                    attribute("gen_ai.provider.name", Json::str(&spans.provider)),
                    attribute("gen_ai.request.model", Json::str(&spans.model)),
                    attribute(
                        "cabasa.cost_usd",
                        Json::Float(data.get("used").map(|used| used.count("cost")).unwrap_or(0) as f64 / 1_000_000.0),
                    ),
                ];
                if let Some(usage) = data.get("usage") {
                    let (read, written) = (usage.count("cache_read"), usage.count("cache_write"));
                    let input = Json::from_u64(usage.count("input") + read + written);
                    about.push(attribute("gen_ai.usage.input_tokens", input));
                    about.push(attribute("gen_ai.usage.output_tokens", Json::from_u64(usage.count("output"))));
                    about.push(attribute("gen_ai.usage.cache_read.input_tokens", Json::from_u64(read)));
                    about.push(attribute("gen_ai.usage.cache_creation.input_tokens", Json::from_u64(written)));
                }
                let error = if record.kind.as_str() == "fail" { data.text("why") } else { "" };
                let name = format!("chat {}", spans.model);
                spans.add(id_of(begun), &root, &name, (begun.time, record.time), error, about);
            }
            "finish" | "lose" => {
                let call = data.text("call");
                let begun = match last(before, &["begin"], call) {
                    Some(begun) => begun,
                    None => continue,
                };
                let error = if record.kind.as_str() == "lose" {
                    "the process ended"
                } else if data.get("is_error") == Some(&Json::Bool(true)) {
                    "tool_error"
                } else {
                    ""
                };
                let about = vec![
                    attribute("gen_ai.operation.name", Json::str("execute_tool")),
                    attribute("gen_ai.tool.name", Json::str(begun.data.text("tool"))),
                    attribute("gen_ai.tool.call.id", Json::str(call)),
                ];
                let name = format!("execute_tool {}", begun.data.text("tool"));
                spans.add(id_of(begun), &root, &name, (begun.time, record.time), error, about);
                let child = data.at("journal.path").and_then(|path| path.as_str()).unwrap_or("");
                if !child.is_empty() {
                    let own = (spans.agent.clone(), spans.provider.clone(), spans.model.clone());
                    collect(&crate::journal::beside_of(path, child), key, spans, id_of(begun))?;
                    (spans.agent, spans.provider, spans.model) = own;
                }
            }
            "approve" | "reject" => {
                let call = data.text("call");
                if let Some(asked) = last(before, &["rule"], call) {
                    if asked.data.text("verdict") == "ask" {
                        let about = vec![
                            attribute("gen_ai.tool.call.id", Json::str(call)),
                            attribute("cabasa.answer", Json::str(&record.kind)),
                            attribute("cabasa.by", Json::str(data.text("by"))),
                        ];
                        spans.add(id_of(asked), &root, "wait_for_person", (asked.time, record.time), "", about);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The trace of a journal and those of its sub-agents, as the body of an OTLP request over HTTP with JSON. Post it to
/// a collector's `/v1/traces`. The ids come from the journal's hashes, so the same step has the same id each time.
pub fn otlp(path: &str, key: &str) -> Result<Json, String> {
    let mut spans = Spans {
        trace: String::new(),
        agent: String::new(),
        provider: String::new(),
        model: String::new(),
        all: Vec::new(),
    };
    collect(path, key, &mut spans, "")?;
    let scope = vec![("name", Json::str("cabasa")), ("version", Json::str(env!("CARGO_PKG_VERSION")))];
    let scoped = vec![("scope", Json::object(scope)), ("spans", Json::Array(spans.all))];
    let resource = vec![("attributes", Json::Array(vec![attribute("service.name", Json::str("cabasa"))]))];
    let one = vec![("resource", Json::object(resource)), ("scopeSpans", Json::Array(vec![Json::object(scoped)]))];
    Ok(Json::object(vec![("resourceSpans", Json::Array(vec![Json::object(one)]))]))
}
