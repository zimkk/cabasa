//! A model that follows a script, to test an agent with no network and no cost.

use std::sync::Mutex;

use crate::json::Json;
use crate::model::{Block, Message, Model, ModelError, Price, Reply, Request, Stop, Usage};
use crate::state::{blocks_from_json, stop_from_text};

/// Gives its replies in order. It keeps the messages of each request, for a test to look at.
pub struct Script {
    replies: Mutex<Vec<Result<Reply, ModelError>>>,
    seen: Mutex<Vec<Vec<Message>>>,
    price: Price,
}

impl Script {
    /// An empty script, which answers with an error.
    pub fn new() -> Script {
        Script { replies: Mutex::new(Vec::new()), seen: Mutex::new(Vec::new()), price: Price::default() }
    }

    /// Gives the answers of a recorded run again. So a run that went wrong becomes a test: change the policy, the
    /// limits or the tools, and see what comes of the same answers.
    ///
    /// The tools do run again, so give the agent ones that are safe to run in a test.
    pub fn from_journal(path: &str, key: &str) -> Result<Script, String> {
        let mut script = Script::new();
        for record in crate::journal::Journal::read(path, key)?.iter() {
            let data = &record.data;
            let part = |name: &str| data.get("usage").map_or(0, |usage| usage.count(name));
            let (blocks, stop) = match record.kind.as_str() {
                "reply" => (blocks_from_json(data.get("blocks"))?, stop_from_text(data.text("stop"))),
                "shorten" => (vec![Block::Text(data.text("text").to_string())], Stop::End),
                _ => continue,
            };
            let usage = Usage {
                input: part("input"),
                output: part("output"),
                cache_read: part("cache_read"),
                cache_write: part("cache_write"),
                fees: part("fees"),
            };
            script = script.then(Ok(Reply { blocks: blocks, stop: stop, usage: usage }));
        }
        Ok(script)
    }

    /// Gives it a price, to test limits on cost. Without one it costs nothing.
    pub fn price(mut self, price: Price) -> Script {
        self.price = price;
        self
    }

    /// Gives this reply or error next.
    pub fn then(self, reply: Result<Reply, ModelError>) -> Script {
        self.replies.lock().unwrap().push(reply);
        self
    }

    /// Answers with text, and ends its turn.
    pub fn says(self, text: &str) -> Script {
        self.then(Ok(Reply {
            blocks: vec![Block::Text(text.to_string())],
            stop: Stop::End,
            usage: Usage { input: 100, output: 20, cache_read: 0, cache_write: 0, fees: 0 },
        }))
    }

    /// Asks for tools, each by its call's id, its name and its input as JSON.
    pub fn calls(self, calls: &[(&str, &str, &str)]) -> Script {
        let mut blocks = Vec::new();
        for (id, name, input) in calls.iter() {
            let input = Json::parse(input).map_err(|_| input.to_string());
            blocks.push(Block::Call { id: id.to_string(), name: name.to_string(), input: input });
        }
        self.then(Ok(Reply {
            blocks: blocks,
            stop: Stop::Tools,
            usage: Usage { input: 100, output: 20, cache_read: 0, cache_write: 0, fees: 0 },
        }))
    }

    /// The messages of each request so far.
    pub fn seen(&self) -> Vec<Vec<Message>> {
        self.seen.lock().unwrap().clone()
    }
}

impl Model for Script {
    fn name(&self) -> String {
        "script".to_string()
    }

    fn price(&self, _: u64) -> Option<Price> {
        Some(self.price)
    }

    fn send(&self, request: &Request<'_>, on_text: &mut dyn FnMut(&str) -> bool) -> Result<Reply, ModelError> {
        self.seen.lock().unwrap().push(request.messages.to_vec());
        let mut replies = self.replies.lock().unwrap();
        if replies.is_empty() {
            return Err(ModelError {
                message: "the script is over".to_string(),
                is_temporary: false,
                wait_seconds: None,
                may_cost: false,
            });
        }
        let reply = replies.remove(0);
        if let Ok(reply) = &reply {
            for block in reply.blocks.iter() {
                if let Block::Text(text) = block {
                    if !on_text(text) {
                        return Err(ModelError {
                            message: "stopped".to_string(),
                            is_temporary: false,
                            wait_seconds: None,
                            may_cost: true,
                        });
                    }
                }
            }
        }
        reply
    }
}
