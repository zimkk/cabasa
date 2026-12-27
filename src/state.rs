//! What a journal's records add up to. A live run and a resumed one go through the same code, so they agree.

use cabasa_kernel::{Amount, Ledger, Stage, Step};

use crate::journal::Record;
use crate::json::Json;
use crate::model::{Block, Message, Role, Stop};
use crate::policy::verdict;

/// A tool call of the latest turn.
#[derive(Clone)]
pub struct Call {
    /// Its turn and its place in that, such as `3.1`.
    pub key: String,
    /// The model's name for this call.
    pub id: String,
    /// The tool's name.
    pub tool: String,
    /// `Err` with the raw text if it isn't JSON.
    pub input: Result<Json, String>,
    /// How far it is.
    pub stage: Stage,
    /// Whether it may run again after a crash without asking. Known once it has started.
    pub is_repeatable: bool,
    /// How often it was started.
    pub starts: u64,
    /// Why it waits or was refused.
    pub because: String,
    /// Whether a person let it run.
    pub is_approved: bool,
    pub(crate) held: Amount,
    pub(crate) answer: Option<(String, bool)>,
}

// The kernel's types derive no `Debug`, since its crate uses nothing but `core`.
impl std::fmt::Debug for Call {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let input = match &self.input {
            Ok(input) => input.to_string(),
            Err(raw) => raw.clone(),
        };
        // `{:?}` escapes what could rewrite a terminal.
        write!(f, "{} {} {:?} ({:?})", self.key, self.tool, input, self.because)
    }
}

/// Where a run stands.
pub struct State {
    /// The agent's name.
    pub agent: String,
    /// What the model sees next.
    pub messages: Vec<Message>,
    /// What was used, and what is held for work that goes on.
    pub ledger: Ledger,
    /// The latest turn's calls, until all have an answer.
    pub calls: Vec<Call>,
    /// The answers so far.
    pub turns: u64,
    /// Whether the model has something to answer.
    pub wants_model: bool,
    /// Why the last answer ended.
    pub stop: Stop,
    pub(crate) pending_turn: Option<Amount>,
    /// How often the answer to the last message was sent back.
    pub(crate) corrections: u32,
    pub(crate) started: Vec<(String, u64)>,
    /// The tokens of the first `known_messages` messages, as the provider last counted them.
    pub(crate) known_tokens: u64,
    pub(crate) known_messages: usize,
}

const NOTHING: Amount = Amount { turns: 0, calls: 0, tokens: 0, cost: 0 };

pub(crate) fn amount_to_json(amount: Amount) -> Json {
    Json::object(vec![
        ("turns", Json::from_u64(amount.turns)),
        ("calls", Json::from_u64(amount.calls)),
        ("tokens", Json::from_u64(amount.tokens)),
        // A cost with no limit is left out.
        ("cost", if amount.cost == u64::MAX { Json::Null } else { Json::from_u64(amount.cost) }),
    ])
}

pub(crate) fn amount_from_json(json: Option<&Json>) -> Result<Amount, String> {
    let json = json.ok_or("an amount is missing".to_string())?;
    let part = |name: &str| json.get(name).and_then(|value| value.as_u64()).ok_or(format!("no amount of {}", name));
    let cost = if json.get("cost") == Some(&Json::Null) { u64::MAX } else { part("cost")? };
    Ok(Amount { turns: part("turns")?, calls: part("calls")?, tokens: part("tokens")?, cost: cost })
}

pub(crate) fn blocks_to_json(blocks: &[Block]) -> Json {
    let mut all = Vec::new();
    for block in blocks.iter() {
        all.push(match block {
            Block::Text(text) => Json::object(vec![("text", Json::str(text))]),
            Block::Call { id, name, input } => {
                let input = match input {
                    Ok(input) => ("input", input.clone()),
                    Err(raw) => ("raw", Json::str(raw)),
                };
                Json::object(vec![("call", Json::str(id)), ("tool", Json::str(name)), input])
            }
            Block::Answer { id, content, is_error } => Json::object(vec![
                ("answer", Json::str(id)),
                ("content", Json::str(content)),
                ("is_error", Json::Bool(*is_error)),
            ]),
            Block::File { media, data } => Json::object(vec![("file", Json::str(media)), ("data", Json::str(data))]),
            Block::Opaque(json) => Json::object(vec![("opaque", json.clone())]),
        });
    }
    Json::Array(all)
}

pub(crate) fn blocks_from_json(json: Option<&Json>) -> Result<Vec<Block>, String> {
    let mut all = Vec::new();
    for block in json.and_then(|json| json.as_array()).ok_or("no blocks".to_string())?.iter() {
        if let Some(Json::Str(text)) = block.get("text") {
            all.push(Block::Text(text.clone()));
        } else if let Some(json) = block.get("opaque") {
            all.push(Block::Opaque(json.clone()));
        } else if let Some(Json::Str(id)) = block.get("call") {
            let input = match block.get("input") {
                Some(input) => Ok(input.clone()),
                None => Err(block.text("raw").to_string()),
            };
            all.push(Block::Call { id: id.clone(), name: block.text("tool").to_string(), input: input });
        } else {
            return Err("an unknown block".to_string());
        }
    }
    Ok(all)
}

pub(crate) fn stop_to_text(stop: &Stop) -> String {
    match stop {
        Stop::End => "end".to_string(),
        Stop::Tools => "tools".to_string(),
        Stop::Length => "length".to_string(),
        Stop::Pause => "pause".to_string(),
        Stop::Refusal => "refusal".to_string(),
        Stop::Other(other) => format!("other: {}", other),
    }
}

pub(crate) fn stop_from_text(text: &str) -> Stop {
    match text {
        "end" => Stop::End,
        "tools" => Stop::Tools,
        "length" => Stop::Length,
        "pause" => Stop::Pause,
        "refusal" => Stop::Refusal,
        other => Stop::Other(other.strip_prefix("other: ").unwrap_or(other).to_string()),
    }
}

impl State {
    /// Takes each step again, and fails at one that the rules refuse.
    pub fn replay(records: &[Record]) -> Result<State, String> {
        let mut state = State {
            agent: String::new(),
            messages: Vec::new(),
            ledger: Ledger::new(NOTHING),
            calls: Vec::new(),
            turns: 0,
            wants_model: false,
            stop: Stop::End,
            pending_turn: None,
            corrections: 0,
            started: Vec::new(),
            known_tokens: 0,
            known_messages: 0,
        };
        for record in records.iter() {
            state
                .apply(&record.kind, &record.data)
                .map_err(|why| format!("record {} ({}): {}", record.number, record.kind, why))?;
        }
        Ok(state)
    }

    pub(crate) fn times_started(&self, tool: &str) -> u64 {
        for (name, count) in self.started.iter() {
            if name.as_str() == tool {
                return *count;
            }
        }
        0
    }

    fn step(&mut self, data: &Json, step: Step) -> Result<usize, String> {
        let key = data.text("call");
        let at = self.calls.iter().position(|call| call.key.as_str() == key).ok_or(format!("no call {}", key))?;
        let call = &mut self.calls[at];
        // The kernel alone says which steps are allowed.
        match call.stage.next(step, call.is_repeatable) {
            Some(stage) => call.stage = stage,
            None => return Err(format!("call {} can't take this step now", key)),
        }
        if !data.text("because").is_empty() {
            call.because = data.text("because").to_string();
        }
        if matches!(call.stage, Stage::Refused) {
            let start = if call.starts == 0 {
                "Not run."
            } else {
                "The process ended while this ran, so it may or may not have taken effect. It wasn't run again."
            };
            call.answer = Some((format!("{} {}", start, call.because), true));
        }
        Ok(at)
    }

    /// Once each call has an answer, they all go to the model in one message.
    fn close_calls(&mut self) {
        if self.calls.is_empty() || self.calls.iter().any(|call| call.answer.is_none()) {
            return;
        }
        let mut blocks = Vec::new();
        for call in self.calls.drain(..) {
            if let Some((content, is_error)) = call.answer {
                blocks.push(Block::Answer { id: call.id, content: content, is_error: is_error });
            }
        }
        self.messages.push(Message { role: Role::User, blocks: blocks });
        self.wants_model = true;
    }

    fn settle_turn(&mut self, data: &Json) -> Result<(), String> {
        let held = self.pending_turn.take().ok_or("there was no request".to_string())?;
        self.ledger = self.ledger.settle(held, amount_from_json(data.get("used"))?);
        Ok(())
    }

    /// Takes one step, or refuses it and changes nothing that matters, since the run then ends with an error.
    pub(crate) fn apply(&mut self, kind: &str, data: &Json) -> Result<(), String> {
        match kind {
            "start" => {
                self.agent = data.text("agent").to_string();
                self.ledger = Ledger::new(amount_from_json(data.get("limits"))?);
            }
            "user" => {
                if self.pending_turn.is_some() || !self.calls.is_empty() {
                    return Err("the run is in the middle of a turn".to_string());
                }
                let mut message = Message::user(data.text("text"));
                if let Some(Json::Array(files)) = data.get("files") {
                    for file in files.iter() {
                        message.blocks.push(Block::File {
                            media: file.text("file").to_string(),
                            data: file.text("data").to_string(),
                        });
                    }
                }
                self.messages.push(message);
                self.wants_model = true;
                self.corrections = 0;
            }
            "turn" => {
                if self.pending_turn.is_some() || !self.calls.is_empty() || !self.wants_model {
                    return Err("the model has nothing to answer".to_string());
                }
                let held = amount_from_json(data.get("held"))?;
                self.ledger = self.ledger.hold(held).ok_or("over the run's limits".to_string())?;
                self.pending_turn = Some(held);
            }
            "fail" => self.settle_turn(data)?,
            "reply" => {
                self.settle_turn(data)?;
                self.turns += 1;
                self.stop = stop_from_text(data.text("stop"));
                let mut blocks = blocks_from_json(data.get("blocks"))?;
                // Providers refuse empty text when it is sent back.
                blocks.retain(|block| !matches!(block, Block::Text(text) if text.is_empty()));
                self.wants_model = false;
                match self.stop {
                    Stop::Refusal => return Ok(()),
                    Stop::Other(_) => {
                        self.wants_model = data.get("again") == Some(&Json::Bool(true));
                        return Ok(());
                    }
                    Stop::Pause => self.wants_model = true,
                    // A call may be incomplete unless the model stopped to wait for it, so it is left out.
                    Stop::Length | Stop::End => blocks.retain(|block| !matches!(block, Block::Call { .. })),
                    Stop::Tools => {}
                }
                for block in blocks.iter() {
                    if let (Stop::Tools, Block::Call { id, name, input }) = (&self.stop, block) {
                        self.calls.push(Call {
                            key: format!("{}.{}", self.turns, self.calls.len() + 1),
                            id: id.clone(),
                            tool: name.clone(),
                            input: input.clone(),
                            stage: Stage::Proposed,
                            is_repeatable: false,
                            starts: 0,
                            because: String::new(),
                            is_approved: false,
                            held: NOTHING,
                            answer: None,
                        });
                    }
                }
                if self.stop == Stop::Tools && self.calls.is_empty() {
                    self.stop = Stop::End;
                }
                if blocks.is_empty() {
                    blocks.push(Block::Text("(no answer)".to_string()));
                }
                self.messages.push(Message { role: Role::Assistant, blocks: blocks });
                self.known_tokens = data.count("context");
                self.known_messages = self.messages.len();
            }
            "shorten" => {
                self.settle_turn(data)?;
                let text = data.text("text");
                if text.is_empty() || !self.wants_model {
                    return Err("there is nothing to shorten".to_string());
                }
                // What a person asked last stays word for word. Tool results are in the text.
                let last = self.messages.pop();
                self.messages.clear();
                self.messages.push(Message::user(&format!(
                    "The conversation so far was too long to keep. These notes stand for it:\n\n{}\n\nGo on from here.",
                    text
                )));
                if let Some(last) = last {
                    if last.blocks.iter().all(|block| matches!(block, Block::Text(_) | Block::File { .. }))
                        && last.role == Role::User
                    {
                        self.messages.push(last);
                    }
                }
                self.known_tokens = 0;
                self.known_messages = 0;
            }
            "correct" => {
                if self.pending_turn.is_some() || !self.calls.is_empty() || self.wants_model {
                    return Err("there is no answer to correct".to_string());
                }
                let text =
                    format!("That answer can't be used: {}\nGive the whole answer again, corrected.", data.text("why"));
                self.messages.push(Message::user(&text));
                self.wants_model = true;
                self.corrections += 1;
            }
            "rule" => {
                self.step(data, Step::Rule(verdict(data.text("verdict"))))?;
                self.close_calls();
            }
            "approve" => {
                let at = self.step(data, Step::Approve)?;
                self.calls[at].is_approved = true;
            }
            "reject" => {
                self.step(data, Step::Reject)?;
                self.close_calls();
            }
            "repeat" => {
                self.step(data, Step::Repeat)?;
            }
            "begin" => {
                let held = amount_from_json(data.get("held"))?;
                let ledger = self.ledger.hold(held).ok_or("over the run's limits".to_string())?;
                let at = self.step(data, Step::Start)?;
                self.ledger = ledger;
                self.calls[at].held = held;
                self.calls[at].starts += 1;
                self.calls[at].is_repeatable = data.get("is_repeatable") == Some(&Json::Bool(true));
                let tool = self.calls[at].tool.clone();
                let count = self.times_started(&tool) + 1;
                self.started.retain(|(name, _)| *name != tool);
                self.started.push((tool, count));
            }
            "finish" | "lose" => {
                let is_lost = kind == "lose";
                let at = self.step(data, if is_lost { Step::Lose } else { Step::Finish })?;
                let held = self.calls[at].held;
                // Nobody knows what a lost call used, so all that it held counts as used.
                let used = if is_lost { held } else { amount_from_json(data.get("used"))? };
                self.ledger = self.ledger.settle(held, used);
                self.calls[at].held = NOTHING;
                if is_lost {
                    self.calls[at].because =
                        "the process ended while this ran, so it may or may not have taken effect".to_string();
                } else {
                    let is_error = data.get("is_error") == Some(&Json::Bool(true));
                    self.calls[at].answer = Some((data.text("content").to_string(), is_error));
                    self.close_calls();
                }
            }
            "end" => {}
            _ => return Err("an unknown kind of record".to_string()),
        }
        Ok(())
    }

    /// The calls that wait for a person.
    pub fn waiting(&self) -> Vec<Call> {
        let mut all = Vec::new();
        for call in self.calls.iter() {
            if matches!(call.stage, Stage::Waiting | Stage::Unknown) {
                all.push(call.clone());
            }
        }
        all
    }

    /// All that was used so far.
    pub fn used(&self) -> Amount {
        used_of(&self.ledger)
    }

    /// The text of the last answer.
    pub fn text(&self) -> String {
        match self.messages.last() {
            Some(message) if message.role == Role::Assistant => text_of(&message.blocks),
            _ => String::new(),
        }
    }
}

pub(crate) fn used_of(ledger: &Ledger) -> Amount {
    Amount {
        turns: ledger.turns.spent.saturating_add(ledger.turns.over),
        calls: ledger.calls.spent.saturating_add(ledger.calls.over),
        tokens: ledger.tokens.spent.saturating_add(ledger.tokens.over),
        cost: ledger.cost.spent.saturating_add(ledger.cost.over),
    }
}

/// The text in some blocks, also where the provider added something to it, such as citations.
pub(crate) fn text_of(blocks: &[Block]) -> String {
    let mut text = String::new();
    for block in blocks.iter() {
        match block {
            Block::Text(more) => text.push_str(more),
            Block::Opaque(json) if json.text("type") == "text" => text.push_str(json.text("text")),
            _ => {}
        }
    }
    text
}
