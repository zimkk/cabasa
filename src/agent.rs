//! The agent: a model, tools, a policy and limits, and the loop that joins them.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use cabasa_kernel::{Amount, Stage};

use crate::attachment::{Attachment, tokens_of};
use crate::budget::Budget;
use crate::journal::Journal;
use crate::json::Json;
use crate::model::{Block, Message, Model, ModelError, Price, Reply, Request, Role, Stop, ToolSpec, Usage};
use crate::policy::{Decision, Policy};
use crate::state::{Call, State, amount_to_json, blocks_to_json, stop_to_text, text_of};
use crate::tool::{Effect, Function, Tool, Work};

/// The most that a run may use. A run stops before a step that could go past one of these.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    /// Requests to the model.
    pub turns: u64,
    pub tool_calls: u64,
    /// All tokens, read and written, over all requests.
    pub tokens: u64,
    /// Millionths of a dollar. `None` sets no limit.
    pub cost: Option<u64>,
    /// How long one `say` or `resume` may take. This cuts off the model's answer, but not a tool.
    pub seconds: u64,
}

impl Limits {
    /// The defaults: 50 turns, 200 tool calls, 2,000,000 tokens, an hour, and no limit on cost.
    pub fn new() -> Limits {
        Limits { turns: 50, tool_calls: 200, tokens: 2_000_000, cost: None, seconds: 3600 }
    }

    /// Requests to the model.
    pub fn turns(mut self, turns: u64) -> Limits {
        self.turns = turns;
        self
    }

    /// Tool calls, and those of sub-agents.
    pub fn tool_calls(mut self, calls: u64) -> Limits {
        self.tool_calls = calls;
        self
    }

    /// All tokens, read and written.
    pub fn tokens(mut self, tokens: u64) -> Limits {
        self.tokens = tokens;
        self
    }

    /// The model has to have a price for this. Cabasa knows those of Claude's current models.
    pub fn dollars(mut self, dollars: f64) -> Limits {
        self.cost = Some((dollars * 1_000_000.0) as u64);
        self
    }

    /// How long one `say` or `resume` may take.
    pub fn seconds(mut self, seconds: u64) -> Limits {
        self.seconds = seconds;
        self
    }

    pub(crate) fn amount(&self) -> Amount {
        Amount { turns: self.turns, calls: self.tool_calls, tokens: self.tokens, cost: self.cost.unwrap_or(u64::MAX) }
    }
}

/// What happens in a run, for a user interface or a log.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Event<'a> {
    /// Some of the answer's text, as it comes.
    Text(&'a str),
    /// A request failed and goes out again. Drop the text since the last `Replied`.
    Retrying { why: &'a str, seconds: u64 },
    /// A long conversation was replaced by these notes. The journal still has all of it.
    Shortened { notes: &'a str },
    /// The answer didn't pass its checks, and goes back to the model.
    Corrected { why: &'a str },
    /// An answer is whole. `cost` is in millionths of a dollar.
    Replied { usage: Usage, cost: u64 },
    /// `verdict` is `allow`, `ask` or `deny`.
    Decided { call: &'a str, tool: &'a str, verdict: &'a str, because: &'a str },
    /// A tool starts.
    Began { call: &'a str, tool: &'a str, input: &'a Json },
    /// A tool ended.
    Finished { call: &'a str, tool: &'a str, content: &'a str, is_error: bool },
}

/// A person's answer to a call that waits.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    /// Says who approved it.
    Approve(String),
    /// Says who rejected it, and why. The model is told why.
    Reject(String, String),
    /// Pauses the run, so that someone can answer later.
    Later,
}

type OnEvent = dyn Fn(&str, &Event<'_>) + Send + Sync;
type Check = dyn Fn(&str) -> Result<(), String> + Send + Sync;
type Rule = dyn Fn(&Call) -> Option<Decision> + Send + Sync;
type Approver = dyn Fn(&Call) -> Answer + Send + Sync;

/// Everything that an agent is, but no run of it. Threads can share one.
pub struct Agent {
    name: String,
    model: Arc<dyn Model>,
    instructions: String,
    tools: Vec<Tool>,
    specs: Vec<ToolSpec>,
    policy: Policy,
    limits: Limits,
    max_tokens: u64,
    max_output: usize,
    retries: u32,
    shorten_at: u64,
    output: Option<Json>,
    checks: Vec<Arc<Check>>,
    corrections: u32,
    rules: Vec<Arc<Rule>>,
    budget: Option<Budget>,
    on_event: Option<Arc<OnEvent>>,
    approver: Option<Arc<Approver>>,
}

/// Collects the parts of an agent. `Agent::new` starts one, and `build` ends it.
pub struct Builder {
    agent: Agent,
}

/// How a run stands when it hands back control.
#[derive(Clone, Debug)]
pub enum Status {
    /// The model gave its last answer.
    Done,
    /// These calls wait for a person. Answer them, and resume.
    Paused(Vec<Call>),
    /// Why it stopped early.
    Stopped(String),
}

/// What a run gives back.
#[derive(Clone)]
#[non_exhaustive]
pub struct Outcome {
    /// Look at this before the text.
    pub status: Status,
    /// The last answer's text.
    pub text: String,
    /// The last answer as JSON, if the agent has an output schema.
    pub json: Option<Json>,
    /// All that the run used so far, with its sub-agents. The cost is in millionths of a dollar.
    pub used: Amount,
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.status, self.text)
    }
}

impl Outcome {
    /// Whether the model gave its last answer.
    pub fn is_done(&self) -> bool {
        matches!(self.status, Status::Done)
    }
}

impl Agent {
    /// Starts an agent with this model.
    pub fn new<M: Model + 'static>(model: M) -> Builder {
        Agent::with(Arc::new(model))
    }

    /// Shares one model, and so its connections, among several agents.
    pub fn with(model: Arc<dyn Model>) -> Builder {
        Builder {
            agent: Agent {
                name: "agent".to_string(),
                model: model,
                instructions: String::new(),
                tools: Vec::new(),
                specs: Vec::new(),
                policy: Policy::new(),
                limits: Limits::new(),
                max_tokens: 64_000,
                max_output: 100_000,
                retries: 4,
                shorten_at: 150_000,
                output: None,
                checks: Vec::new(),
                corrections: 2,
                rules: Vec::new(),
                budget: None,
                on_event: None,
                approver: None,
            },
        }
    }

    /// Does one task, and keeps its journal in memory.
    pub fn run(&self, text: &str) -> Result<Outcome, String> {
        self.start(Journal::in_memory())?.say(text)
    }

    /// Starts a run with an empty journal, or goes on with the run in it.
    pub fn start(&self, journal: Journal) -> Result<Run<'_>, String> {
        self.start_within(journal, self.limits, None)
    }

    /// The caller's approver and listener serve an agent that has none of its own.
    fn start_within(&self, journal: Journal, limits: Limits, caller: Option<&Run<'_>>) -> Result<Run<'_>, String> {
        let state = State::replay(journal.records())?;
        let is_new = journal.records().is_empty();
        let mut run = Run {
            agent: self,
            journal: journal,
            state: state,
            seconds: limits.seconds,
            approver: self.approver.clone().or(caller.and_then(|caller| caller.approver.clone())),
            on_event: self.on_event.clone().or(caller.and_then(|caller| caller.on_event.clone())),
            budget: self.budget.clone().or(caller.and_then(|caller| caller.budget.clone())),
            stopper: caller.map(|caller| caller.stopper.clone()).unwrap_or(Stopper::new()),
            is_root: caller.is_none(),
        };
        if is_new {
            run.record(
                "start",
                Json::object(vec![
                    ("agent", Json::str(&self.name)),
                    ("model", Json::Str(self.model.name())),
                    ("provider", Json::Str(self.model.provider())),
                    ("limits", amount_to_json(limits.amount())),
                ]),
                false,
            )?;
        } else if run.state.agent != self.name {
            return Err(format!("the journal is of the agent `{}`, not `{}`", run.state.agent, self.name));
        }
        run.recover()?;
        Ok(run)
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.tools.iter().all(|tool| tool.is_repeatable)
    }

    /// A model without a price, here or in a sub-agent. No limit on cost can hold for it.
    fn unpriced(&self) -> Option<String> {
        if self.model.price(0).is_none() {
            return Some(self.model.name());
        }
        self.unpriced_below()
    }

    fn unpriced_below(&self) -> Option<String> {
        for tool in self.tools.iter() {
            if let Work::Agent(agent, _) = &tool.work {
                if let Some(name) = agent.unpriced() {
                    return Some(name);
                }
            }
        }
        None
    }

    fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.spec.name.as_str() == name)
    }

    fn clip(&self, text: String) -> String {
        if text.len() <= self.max_output {
            return text;
        }
        let mut end = self.max_output;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}\n[cut off here: the whole result has {} bytes]", &text[..end], text.len())
    }

    /// Runs a call that has begun. Gives its result, all that it used, and a sub-agent's journal.
    fn work(&self, call: &Call, held: Amount, parent: &Run<'_>) -> Done {
        let once = Amount { turns: 0, calls: 1, tokens: 0, cost: 0 };
        let failed = |why: String| Done { result: Err(why), used: once, journal: Json::Null };
        let input = match &call.input {
            Ok(input) => input,
            Err(_) => return failed("the input isn't JSON".to_string()),
        };
        let tool = self.tool(&call.tool);
        match tool.map(|tool| &tool.work) {
            Some(Work::Function(function)) => {
                let result = match tool.and_then(|tool| tool.longest) {
                    None => function(input),
                    Some(longest) => run_for(longest, function.clone(), input.clone()),
                };
                Done { result: result, used: once, journal: Json::Null }
            }
            Some(Work::Agent(agent, share)) => {
                // It keeps its own limits, those of its share, and what its caller still had.
                let own = &agent.limits;
                let caller = if held.cost == 0 { share.cost } else { Some(held.cost) };
                let limits = Limits {
                    turns: held.turns.min(own.turns),
                    tool_calls: (held.calls - 1).min(own.tool_calls),
                    tokens: held.tokens.min(own.tokens),
                    cost: match (caller, own.cost) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    },
                    seconds: share.seconds.min(own.seconds),
                };
                let journal = parent.journal.beside(&format!("{}-{}", call.key, call.starts));
                let made = journal.and_then(|journal| agent.start_within(journal, limits, Some(parent)));
                let mut run = match made {
                    Ok(run) => run,
                    Err(why) => return failed(why),
                };
                let result = match run.say(input.text("task")) {
                    Ok(outcome) => match outcome.status {
                        Status::Done => Ok(outcome.text),
                        Status::Paused(_) => Err(format!(
                            "{} stopped, since a call needs approval and nobody is there to give it. So far: {}",
                            agent.name, outcome.text
                        )),
                        Status::Stopped(why) => {
                            Err(format!("{} stopped: {}. So far: {}", agent.name, why, outcome.text))
                        }
                    },
                    Err(why) => Err(why),
                };
                let mut used = run.state.used();
                used.calls = used.calls.saturating_add(1);
                let journal = Json::object(vec![
                    ("path", Json::str(run.journal.path())),
                    ("head", Json::Str(run.journal.head())),
                ]);
                Done { result: result, used: used, journal: journal }
            }
            _ => failed("the tool is gone".to_string()),
        }
    }
}

/// Runs a tool on a thread of its own, and leaves it behind if it takes too long.
fn run_for(longest: u64, function: Arc<Function>, input: Json) -> Result<String, String> {
    let (sender, answer) = channel();
    std::thread::spawn(move || {
        let _ = sender.send(function(&input));
    });
    match answer.recv_timeout(Duration::from_secs(longest)) {
        Ok(result) => result,
        Err(RecvTimeoutError::Timeout) => {
            Err(format!("The tool gave no answer in {} seconds. It may still take effect.", longest))
        }
        Err(RecvTimeoutError::Disconnected) => {
            Err("The tool broke off, so it may or may not have taken effect.".to_string())
        }
    }
}

struct Done {
    result: Result<String, String>,
    used: Amount,
    journal: Json,
}

impl Builder {
    /// For the journal and events. A journal can go on only with an agent of the same name.
    pub fn name(mut self, name: &str) -> Builder {
        self.agent.name = name.to_string();
        self
    }

    /// The system prompt.
    pub fn instructions(mut self, text: &str) -> Builder {
        self.agent.instructions = text.to_string();
        self
    }

    /// Adds a tool.
    pub fn tool(mut self, tool: Tool) -> Builder {
        self.agent.tools.push(tool);
        self
    }

    /// Adds several tools, as from an MCP server.
    pub fn tools(mut self, tools: Vec<Tool>) -> Builder {
        self.agent.tools.extend(tools);
        self
    }

    /// Decides which calls run. Without one, what only reads runs, and the rest asks.
    pub fn policy(mut self, policy: Policy) -> Builder {
        self.agent.policy = policy;
        self
    }

    /// The most that each run may use.
    pub fn limits(mut self, limits: Limits) -> Builder {
        self.agent.limits = limits;
        self
    }

    /// The longest answer to one request. The run's limits can make it shorter.
    pub fn max_tokens(mut self, tokens: u64) -> Builder {
        self.agent.max_tokens = tokens;
        self
    }

    /// How many bytes of a tool's result the model sees.
    pub fn max_tool_output(mut self, bytes: usize) -> Builder {
        self.agent.max_output = bytes;
        self
    }

    /// How often a request that failed for a passing reason goes out again.
    pub fn retries(mut self, count: u32) -> Builder {
        self.agent.retries = count;
        self
    }

    /// How many tokens a conversation may reach before the model writes notes that replace it, 150,000 unless
    /// you set this. Set it to about half of what a small model can read. `u64::MAX` turns this off.
    pub fn shorten_at(mut self, tokens: u64) -> Builder {
        self.agent.shorten_at = tokens;
        self
    }

    /// Makes the last answer JSON that fits this schema.
    pub fn output(mut self, schema: Json) -> Builder {
        self.agent.output = Some(schema);
        self
    }

    /// Checks the last answer's text. An `Err` goes back to the model, which tries again. Several checks all have
    /// to pass, after the schema of `output`.
    pub fn check<F: Fn(&str) -> Result<(), String> + Send + Sync + 'static>(mut self, function: F) -> Builder {
        self.agent.checks.push(Arc::new(function));
        self
    }

    /// How often an answer goes back to the model before the run stops, 2 times unless you set this.
    pub fn corrections(mut self, count: u32) -> Builder {
        self.agent.corrections = count;
        self
    }

    /// Judges each call in code, beside the policy. It can only make the policy stricter, and `None` says nothing.
    /// It has to be quick, and may come more than once for a call.
    pub fn rule<F: Fn(&Call) -> Option<Decision> + Send + Sync + 'static>(mut self, function: F) -> Builder {
        self.agent.rules.push(Arc::new(function));
        self
    }

    /// Shares a budget with other runs. A run waits while others hold what it needs, and stops once it is used up.
    /// Sub-agents draw on it too.
    pub fn budget(mut self, budget: &Budget) -> Builder {
        self.agent.budget = Some(budget.clone());
        self
    }

    /// Calls this with the agent's name at each event. It may come from several threads at once.
    pub fn on_event<F: Fn(&str, &Event<'_>) + Send + Sync + 'static>(mut self, function: F) -> Builder {
        self.agent.on_event = Some(Arc::new(function));
        self
    }

    /// Asks a person right away. Without this, a run pauses where it needs one.
    pub fn approver<F: Fn(&Call) -> Answer + Send + Sync + 'static>(mut self, function: F) -> Builder {
        self.agent.approver = Some(Arc::new(function));
        self
    }

    /// Checks that the parts fit together.
    pub fn build(self) -> Result<Arc<Agent>, String> {
        let mut agent = self.agent;
        for (i, tool) in agent.tools.iter().enumerate() {
            let name = tool.spec.name.as_str();
            let is_plain = name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
            if name.is_empty() || name.len() > 64 || !is_plain {
                return Err(format!("the tool's name `{}` needs 1 to 64 letters, digits, `_` or `-`", name));
            }
            if matches!(tool.work, Work::Missing) {
                return Err(format!("the tool `{}` has no `runs`", name));
            }
            if agent.tools[..i].iter().any(|other| other.spec.name.as_str() == name) {
                return Err(format!("two tools are named `{}`", name));
            }
        }
        let is_shared = agent.budget.as_ref().is_some_and(|budget| budget.limits_cost());
        let mut unpriced = if is_shared || agent.limits.cost.is_some() { agent.unpriced() } else { None };
        for tool in agent.tools.iter() {
            if let (None, Work::Agent(helper, share)) = (&unpriced, &tool.work) {
                if share.cost.is_some() {
                    unpriced = helper.unpriced();
                }
            }
        }
        if let Some(name) = unpriced {
            return Err(format!("a limit on cost needs the price of {}: set it on the model", name));
        }
        agent.specs = agent.tools.iter().map(|tool| tool.spec.clone()).collect();
        Ok(Arc::new(agent))
    }
}

/// A run in progress, with its journal.
pub struct Run<'a> {
    agent: &'a Agent,
    journal: Journal,
    state: State,
    seconds: u64,
    approver: Option<Arc<Approver>>,
    on_event: Option<Arc<OnEvent>>,
    budget: Option<Budget>,
    stopper: Stopper,
    /// Whether no other run called this one.
    is_root: bool,
}

/// Stops a run from another thread, such as one that serves a button. Get it from `Run::stopper`.
#[derive(Clone)]
pub struct Stopper {
    is_on: Arc<AtomicBool>,
}

impl Stopper {
    fn new() -> Stopper {
        Stopper { is_on: Arc::new(AtomicBool::new(false)) }
    }

    /// Cuts off the model's answer, also a sub-agent's. A tool that has started ends first, and no other starts.
    /// If the run isn't working now, its next `say` or `resume` stops at once.
    pub fn stop(&self) {
        self.is_on.store(true, Ordering::SeqCst);
    }

    fn is_on(&self) -> bool {
        self.is_on.load(Ordering::SeqCst)
    }
}

const SHORTEN: &str = "\
This conversation is getting too long, so notes will replace it. Write them now, for yourself. You will see only \
the notes, and not what is above. Include:
- what the user asked for, in their words, with every condition and preference
- what was done and decided, and what came of it
- facts, names, numbers and paths from tools that you still need, and which tool each came from
- what is left to do
Answer with the notes only, and don't call a tool.";

/// What to hold for a request that reads `context` tokens, or what has no room for it. The answer gets as many tokens
/// as fit.
/// A sub-agent's share, or half of what is left if that is less. The rest is for the caller itself, for others beside
/// it, and for going on if the process dies meanwhile, since a share then counts as used.
fn part(share: u64, left: u64) -> u64 {
    if share < left || left == u64::MAX { share } else { left.div_ceil(2) }
}

/// Few answers are longer, in tokens.
const ROOMY_ANSWER: u64 = 8_000;

fn room(left: Amount, context: u64, fees: u64, price: Option<Price>, max_tokens: u64) -> Result<Amount, &'static str> {
    if left.turns == 0 {
        return Err("turns");
    }
    let least = SMALLEST_ANSWER.min(max_tokens);
    let mut longest = max_tokens.min(left.tokens.saturating_sub(context));
    if longest < least {
        return Err("tokens");
    }
    let mut cost = 0;
    if let Some(price) = price {
        let dearest = Price { input: price.input.max(price.cache_write), ..price };
        let reading = dearest.of(&Usage { input: context, fees: fees, ..Usage::default() });
        let affordable = (left.cost.saturating_sub(reading) as u128 * 1_000_000) / (price.output.max(1) as u128);
        let affordable = affordable.min(u64::MAX as u128) as u64;
        // Half of what is left, unless that is little. If the process dies now, all that was held counts as used,
        // and the run could never go on.
        longest = longest.min(affordable.min((affordable / 2).max(ROOMY_ANSWER)));
        if longest < least {
            return Err("cost");
        }
        cost = dearest.of(&Usage { input: context, output: longest, fees: fees, ..Usage::default() });
    }
    Ok(Amount { turns: 1, calls: 0, tokens: context + longest, cost: cost })
}

const NOTHING: Amount = Amount { turns: 0, calls: 0, tokens: 0, cost: 0 };

/// Some number below 250.
fn jitter() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => since.subsec_nanos() as u64 / 1000 % 250,
        Err(_) => 0,
    }
}

/// The fewest tokens for an answer that make a request worth sending.
const SMALLEST_ANSWER: u64 = 256;

fn size_of(message: &Message) -> u64 {
    let mut size: u64 = 16;
    for block in message.blocks.iter() {
        size += 32
            + match block {
                Block::Text(text) => text.len(),
                Block::Call { id, name, input } => {
                    id.len()
                        + name.len()
                        + match input {
                            Ok(input) => input.to_string().len(),
                            Err(raw) => raw.len(),
                        }
                }
                Block::Answer { id, content, .. } => id.len() + content.len(),
                // Twice, since the sum of bytes is halved.
                Block::File { media, data } => 2 * tokens_of(media, data) as usize,
                Block::Opaque(json) => json.to_string().len(),
            } as u64;
    }
    size
}

impl<'a> Run<'a> {
    /// Whether something is left to do, as after a crash or an approval. Then call `resume`.
    pub fn is_open(&self) -> bool {
        self.state.wants_model || !self.state.calls.is_empty()
    }

    /// The conversation, the open calls and the budget.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The record of this run.
    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    fn tell(&self, event: &Event<'_>) {
        if let Some(on_event) = &self.on_event {
            on_event(&self.agent.name, event);
        }
    }

    /// A step takes effect here and in the journal, or not at all.
    fn record(&mut self, kind: &str, data: Json, is_durable: bool) -> Result<(), String> {
        self.state.apply(kind, &data)?;
        self.journal.append(kind, data, is_durable)
    }

    /// Settles what a process that ended left open.
    fn recover(&mut self) -> Result<(), String> {
        if let Some(held) = self.state.pending_turn {
            let why = "the process ended during the request";
            self.record("fail", Json::object(vec![("why", Json::str(why)), ("used", amount_to_json(held))]), false)?;
        }
        for call in self.state.calls.clone().iter() {
            if !matches!(call.stage, Stage::Started) {
                continue;
            }
            self.record("lose", Json::object(vec![("call", Json::str(&call.key))]), true)?;
            if call.is_repeatable {
                self.record("repeat", Json::object(vec![("call", Json::str(&call.key))]), false)?;
            }
        }
        Ok(())
    }

    /// Gives the agent something to do, and works until it is done, paused or stopped.
    pub fn say(&mut self, text: &str) -> Result<Outcome, String> {
        self.show(text, &[])
    }

    /// Like `say`, with pictures or PDF documents.
    pub fn show(&mut self, text: &str, files: &[Attachment]) -> Result<Outcome, String> {
        let mut data = vec![("text", Json::str(text))];
        if !files.is_empty() {
            let one = |file: &Attachment| {
                Json::object(vec![("file", Json::str(&file.media)), ("data", Json::str(&file.data))])
            };
            data.push(("files", Json::Array(files.iter().map(one).collect())));
        }
        self.record("user", Json::object(data), false)?;
        self.resume()
    }

    /// Lets a waiting call run at the next `resume`. `by` says who allowed it.
    pub fn approve(&mut self, call: &str, by: &str) -> Result<(), String> {
        self.record("approve", Json::object(vec![("call", Json::str(call)), ("by", Json::str(by))]), true)
    }

    /// Refuses an open call. The model is told why.
    pub fn reject(&mut self, call: &str, by: &str, because: &str) -> Result<(), String> {
        let because = if because.is_empty() { "A person said no." } else { because };
        self.record(
            "reject",
            Json::object(vec![("call", Json::str(call)), ("by", Json::str(by)), ("because", Json::str(because))]),
            true,
        )
    }

    /// Refuses every call that is still open, so that `say` can take the conversation elsewhere.
    pub fn reject_all(&mut self, by: &str, because: &str) -> Result<(), String> {
        for call in self.state.calls.clone().iter() {
            if call.answer.is_some() {
                continue;
            }
            if matches!(call.stage, Stage::Proposed) {
                self.decide(call, false)?;
            }
            if self.call(&call.key).is_some_and(|call| call.answer.is_none()) {
                self.reject(&call.key, by, because)?;
            }
        }
        Ok(())
    }

    /// Can stop this run from another thread.
    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    /// Why no further step may begin.
    fn ending(&self, begun: Instant) -> Option<&'static str> {
        if self.stopper.is_on() {
            Some("someone stopped the run")
        } else if begun.elapsed().as_secs() >= self.seconds {
            Some("the time is up")
        } else {
            None
        }
    }

    /// Goes on from where the journal ends.
    pub fn resume(&mut self) -> Result<Outcome, String> {
        let begun = Instant::now();
        let mut failures = 0;
        loop {
            if let Some(why) = self.ending(begun) {
                if self.is_root {
                    // A later `resume` goes on.
                    self.stopper.is_on.store(false, Ordering::SeqCst);
                }
                return self.outcome(Status::Stopped(why.to_string()));
            }
            if !self.state.calls.is_empty() {
                let waiting = self.calls(begun)?;
                if self.ending(begun).is_some() {
                    continue;
                }
                if !waiting.is_empty() {
                    return self.outcome(Status::Paused(waiting));
                }
                continue;
            }
            if !self.state.wants_model {
                let status = match &self.state.stop {
                    Stop::End | Stop::Tools | Stop::Pause => match self.flaw_of_answer() {
                        None => Status::Done,
                        Some(why) if self.state.corrections < self.agent.corrections => {
                            self.record("correct", Json::object(vec![("why", Json::str(&why))]), false)?;
                            self.tell(&Event::Corrected { why: &why });
                            continue;
                        }
                        Some(why) => Status::Stopped(why),
                    },
                    Stop::Length => Status::Stopped("the answer was cut off at its longest length".to_string()),
                    Stop::Refusal => Status::Stopped("the model declined".to_string()),
                    Stop::Other(why) => Status::Stopped(format!("the model stopped: {}", why)),
                };
                return self.outcome(status);
            }
            let is_long = self.state.messages.len() > 2 && self.context_size() > self.agent.shorten_at;
            match self.turn(is_long, begun)? {
                Turn::Replied => failures = 0,
                Turn::Busy => std::thread::sleep(Duration::from_millis(20 + jitter() / 10)),
                Turn::NoRoom(what) => {
                    return self
                        .outcome(Status::Stopped(format!("the limit on {} leaves no room for another turn", what)));
                }
                // The reason is at the top of the loop.
                Turn::Failed(_) if self.ending(begun).is_some() => {}
                Turn::Failed(error) => {
                    failures += 1;
                    if !error.is_temporary || failures > self.agent.retries {
                        return self.outcome(Status::Stopped(error.message));
                    }
                    let seconds = match error.wait_seconds {
                        Some(seconds) => seconds.min(120),
                        None => 1u64 << (failures - 1).min(5),
                    };
                    self.tell(&Event::Retrying { why: &error.message, seconds: seconds });
                    // Up to a quarter more, so that many runs that failed together don't come back together.
                    let end = Instant::now() + Duration::from_millis(seconds * (1000 + jitter()));
                    while Instant::now() < end && self.ending(begun).is_none() {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
    }

    /// Why the last answer can't be the result.
    fn flaw_of_answer(&self) -> Option<String> {
        let text = self.state.text();
        if let Some(schema) = &self.agent.output {
            match Json::parse(&text) {
                Ok(value) => {
                    if let Err(why) = crate::schema::check(schema, &value) {
                        return Some(format!("the answer doesn't fit its schema: {}", why));
                    }
                }
                Err(why) => return Some(format!("the answer isn't JSON: {}", why)),
            }
        }
        for check in self.agent.checks.iter() {
            if let Err(why) = check(&text) {
                return Some(why);
            }
        }
        None
    }

    fn outcome(&mut self, status: Status) -> Result<Outcome, String> {
        let text = self.state.text();
        let has_json = matches!(status, Status::Done) && self.agent.output.is_some();
        let json = if has_json { Json::parse(&text).ok() } else { None };
        let word = match &status {
            Status::Done => "done".to_string(),
            Status::Paused(_) => "paused".to_string(),
            Status::Stopped(why) => format!("stopped: {}", why),
        };
        let data = Json::object(vec![("status", Json::Str(word))]);
        // Whoever looks again and again at a run that waits doesn't make its journal longer.
        if !self.journal.records().last().is_some_and(|last| last.kind == "end" && last.data == data) {
            self.record("end", data, true)?;
        }
        Ok(Outcome { status: status, text: text, json: json, used: self.state.used() })
    }

    /// A guess at the tokens that the next request reads, which errs on the high side.
    fn context_size(&self) -> u64 {
        let mut size = 0;
        if self.state.known_messages == 0 {
            size += 1000 + self.agent.instructions.len() as u64;
            for spec in self.agent.specs.iter() {
                size += (spec.name.len() + spec.description.len() + spec.schema.to_string().len()) as u64;
            }
        }
        for message in self.state.messages[self.state.known_messages..].iter() {
            size += size_of(message);
        }
        self.state.known_tokens + size.div_ceil(2)
    }

    /// Asks the model for its next answer, or for notes to replace the conversation.
    fn turn(&mut self, is_shortening: bool, begun: Instant) -> Result<Turn, String> {
        let agent = self.agent;
        let extra = agent.model.extra();
        let context = self.context_size() + extra.input + if is_shortening { SHORTEN.len() as u64 } else { 0 };
        let price = agent.model.price(context);
        let mut held = match room(self.state.ledger.left(), context, extra.fees, price, agent.max_tokens) {
            Ok(held) => held,
            Err(what) => return Ok(Turn::NoRoom(what)),
        };
        let mut ticket = 0;
        if let Some(budget) = &self.budget {
            let (left, is_waited_on) = budget.look()?;
            let shared = room(left, context, extra.fees, price, agent.max_tokens);
            let is_less = shared.map(|shared| shared.tokens < held.tokens).unwrap_or(true);
            // Others may give back most of what they hold, and a longer answer is worth the wait.
            if is_less && is_waited_on {
                return Ok(Turn::Busy);
            }
            match shared {
                Ok(shared) if is_less => held = shared,
                Ok(_) => {}
                Err("turns") => return Ok(Turn::NoRoom("turns of the shared budget")),
                Err("tokens") => return Ok(Turn::NoRoom("tokens of the shared budget")),
                Err(_) => return Ok(Turn::NoRoom("cost of the shared budget")),
            }
            // Another run may have been faster.
            match budget.hold(held)? {
                Some(id) => ticket = id,
                None => return Ok(Turn::Busy),
            }
        }
        let longest = held.tokens - context;
        let recorded = self.record("turn", Json::object(vec![("held", amount_to_json(held))]), false);
        if recorded.is_err() {
            self.settle(ticket, held, NOTHING)?;
        }
        recorded?;

        let mut messages = Vec::new();
        if is_shortening {
            messages = self.state.messages.clone();
            messages.push(Message::user(SHORTEN));
        }
        let request = Request {
            system: &agent.instructions,
            messages: if is_shortening { &messages } else { &self.state.messages },
            tools: &agent.specs,
            max_tokens: longest,
            output: if is_shortening { None } else { agent.output.as_ref() },
        };
        let mut renewed = Instant::now();
        let reply = agent.model.send(&request, &mut |text| {
            if let Some(budget) = self.budget.as_ref().filter(|_| renewed.elapsed().as_secs() >= 30) {
                // If this fails, the share counts as used, which is safe.
                let _ = budget.renew(ticket);
                renewed = Instant::now();
            }
            if !text.is_empty() && !is_shortening {
                self.tell(&Event::Text(text));
            }
            self.ending(begun).is_none()
        });
        match reply {
            Ok(reply) => {
                let (used, context) = self.used_by(&reply, held, context);
                // The journal gets the answer also if the budget's file fails.
                let settled = self.settle(ticket, held, used);
                if !is_shortening {
                    self.take_reply(reply, used, context)?;
                    settled?;
                    return Ok(Turn::Replied);
                }
                settled?;
                let notes = if reply.stop == Stop::End { text_of(&reply.blocks) } else { String::new() };
                if notes.is_empty() {
                    let why =
                        format!("the model wrote no notes to shorten the conversation: {}", stop_to_text(&reply.stop));
                    let data = vec![("why", Json::str(&why)), ("used", amount_to_json(used))];
                    self.record("fail", Json::object(data), false)?;
                    let error = ModelError { message: why, is_temporary: true, wait_seconds: Some(0), may_cost: true };
                    return Ok(Turn::Failed(error));
                }
                let data = vec![("text", Json::str(&notes)), ("used", amount_to_json(used))];
                self.record("shorten", Json::object(data), false)?;
                self.tell(&Event::Shortened { notes: &notes });
                Ok(Turn::Replied)
            }
            Err(error) => {
                let used = if error.may_cost { held } else { NOTHING };
                let settled = self.settle(ticket, held, used);
                let data = vec![("why", Json::str(&error.message)), ("used", amount_to_json(used))];
                self.record("fail", Json::object(data), false)?;
                settled?;
                Ok(Turn::Failed(error))
            }
        }
    }

    /// What an answer used, and how long the conversation is with it.
    fn settle(&self, ticket: u64, held: Amount, used: Amount) -> Result<(), String> {
        self.budget.as_ref().map_or(Ok(()), |budget| budget.settle(ticket, held, used))
    }

    fn used_by(&self, reply: &Reply, held: Amount, context: u64) -> (Amount, u64) {
        if reply.usage.total() == 0 {
            // The server didn't say. So all that was held counts, or no limit would hold.
            let answer = Message { role: Role::Assistant, blocks: reply.blocks.clone() };
            return (held, context + size_of(&answer).div_ceil(2));
        }
        // The price can depend on the length, and only now is that known for sure.
        let read = reply.usage.input + reply.usage.cache_read + reply.usage.cache_write;
        let cost = match self.agent.model.price(read) {
            Some(price) => price.of(&reply.usage),
            None => 0,
        };
        let tokens = reply.usage.total();
        (Amount { turns: 1, calls: 0, tokens: tokens, cost: cost }, tokens)
    }

    fn take_reply(&mut self, reply: Reply, used: Amount, context: u64) -> Result<(), String> {
        // The provider couldn't make the answer fit its schema, and the same request may work.
        let is_again = reply.stop == Stop::Other("schema_enforcement_failed".to_string());
        self.record(
            "reply",
            Json::object(vec![
                ("stop", Json::Str(stop_to_text(&reply.stop))),
                ("blocks", blocks_to_json(&reply.blocks)),
                ("used", amount_to_json(used)),
                (
                    "usage",
                    Json::object(vec![
                        ("input", Json::from_u64(reply.usage.input)),
                        ("output", Json::from_u64(reply.usage.output)),
                        ("cache_read", Json::from_u64(reply.usage.cache_read)),
                        ("cache_write", Json::from_u64(reply.usage.cache_write)),
                        ("fees", Json::from_u64(reply.usage.fees)),
                    ]),
                ),
                ("context", Json::from_u64(context)),
                ("again", Json::Bool(is_again)),
            ]),
            false,
        )?;
        self.tell(&Event::Replied { usage: reply.usage, cost: used.cost });
        Ok(())
    }

    /// Why a call can't run, whatever the policy says.
    fn flaw(&self, call: &Call) -> Option<String> {
        let tool = match self.agent.tool(&call.tool) {
            Some(tool) => tool,
            None => return Some(format!("There is no tool `{}`.", call.tool)),
        };
        match &call.input {
            Err(raw) => Some(format!("The input isn't valid JSON: {}", raw)),
            Ok(input) => match crate::schema::check(&tool.spec.schema, input) {
                Ok(()) => None,
                Err(why) => Some(format!("The input doesn't fit the tool's schema. {}", why)),
            },
        }
    }

    fn decide(&mut self, call: &Call, is_recheck: bool) -> Result<(), String> {
        let (verdict, because) = match self.flaw(call) {
            Some(flaw) => ("deny", flaw),
            None => {
                // Calls of this turn count too, as soon as they may run.
                let mut started = self.state.times_started(&call.tool) - call.starts;
                for other in self.state.calls.iter() {
                    let is_ahead = matches!(other.stage, Stage::Cleared | Stage::Waiting);
                    if is_ahead && other.tool == call.tool && other.key != call.key && !is_recheck {
                        started += 1;
                    }
                }
                let effect = self.agent.tool(&call.tool).map(|tool| tool.effect).unwrap_or(Effect::Destructive);
                let nothing = Json::Null;
                let mut decision =
                    self.agent.policy.decide(&call.tool, effect, call.input.as_ref().unwrap_or(&nothing), started);
                for rule in self.agent.rules.iter() {
                    if let Some(other) = rule(call) {
                        decision = decision.and(other);
                    }
                }
                (decision.verdict, decision.because)
            }
        };
        if is_recheck && (verdict == "allow" || (verdict == "ask" && call.is_approved)) {
            return Ok(());
        }
        self.record(
            "rule",
            Json::object(vec![
                ("call", Json::str(&call.key)),
                ("verdict", Json::str(verdict)),
                ("because", Json::str(&because)),
            ]),
            false,
        )?;
        self.tell(&Event::Decided { call: &call.key, tool: &call.tool, verdict: verdict, because: &because });
        Ok(())
    }

    /// Takes the turn's calls as far as they go, and gives those that wait for a person.
    fn calls(&mut self, begun: Instant) -> Result<Vec<Call>, String> {
        for call in self.state.calls.clone().iter() {
            match call.stage {
                Stage::Proposed => self.decide(call, false)?,
                // The policy may have become stricter since this was cleared, as by an update between two processes.
                Stage::Cleared => self.decide(call, true)?,
                _ => {}
            }
        }
        if let Some(approver) = self.approver.clone() {
            for call in self.state.waiting().iter() {
                match approver(call) {
                    Answer::Approve(by) => self.approve(&call.key, &by)?,
                    Answer::Reject(by, because) => self.reject(&call.key, &by, &because)?,
                    Answer::Later => {}
                }
            }
        }
        let ready: Vec<String> = self
            .state
            .calls
            .iter()
            .filter(|call| matches!(call.stage, Stage::Cleared))
            .map(|call| call.key.clone())
            .collect();
        let mut at = 0;
        while at < ready.len() && self.ending(begun).is_none() {
            // Neighbours that only read run together, and any other call runs alone, in the model's order.
            let mut end = at + 1;
            while end < ready.len() && end - at < 16 && self.only_reads(&ready[at]) && self.only_reads(&ready[end]) {
                end += 1;
            }
            self.run_group(&ready[at..end])?;
            at = end;
        }
        Ok(self.state.waiting())
    }

    fn call(&self, key: &str) -> Option<&Call> {
        self.state.calls.iter().find(|call| call.key.as_str() == key)
    }

    fn only_reads(&self, key: &str) -> bool {
        match self.call(key).and_then(|call| self.agent.tool(&call.tool)) {
            Some(tool) => tool.effect == Effect::Read,
            None => false,
        }
    }

    /// What to hold for a call, or which limit has no room for it.
    fn share(&self, call: &Call) -> Result<Amount, &'static str> {
        let left = self.state.ledger.left();
        if left.calls == 0 {
            return Err("tool calls");
        }
        let mut held = Amount { turns: 0, calls: 1, tokens: 0, cost: 0 };
        if let Some(Work::Agent(_, share)) = self.agent.tool(&call.tool).map(|tool| &tool.work) {
            held.turns = part(share.turns, left.turns);
            held.calls = part(share.tool_calls, left.calls - 1) + 1;
            held.tokens = part(share.tokens, left.tokens);
            if held.turns == 0 {
                return Err("turns");
            }
            if held.tokens == 0 {
                return Err("tokens");
            }
            if self.state.ledger.cost.limit != u64::MAX {
                held.cost = part(share.cost.unwrap_or(u64::MAX), left.cost);
                if held.cost == 0 {
                    return Err("cost");
                }
            }
        }
        Ok(held)
    }

    fn run_group(&mut self, keys: &[String]) -> Result<(), String> {
        let mut begun: Vec<(Call, Amount)> = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let call = match self.call(key) {
                Some(call) => call.clone(),
                None => continue,
            };
            let held = match self.share(&call) {
                Ok(held) => held,
                Err(what) => {
                    self.reject(key, "cabasa", &format!("The run's limit on {} is used up.", what))?;
                    continue;
                }
            };
            let is_repeatable = self.agent.tool(&call.tool).map(|tool| tool.is_repeatable).unwrap_or(false);
            // The journal says that a call begins before it does. If it can't be repeated, that has to be on
            // the disk, and the last of a group syncs those before it.
            let is_durable =
                !is_repeatable || (i + 1 == keys.len() && begun.iter().any(|(call, _)| !call.is_repeatable));
            self.record(
                "begin",
                Json::object(vec![
                    ("call", Json::str(key)),
                    ("tool", Json::str(&call.tool)),
                    ("is_repeatable", Json::Bool(is_repeatable)),
                    ("held", amount_to_json(held)),
                ]),
                is_durable,
            )?;
            let call = match self.call(key) {
                Some(call) => call.clone(),
                None => continue,
            };
            if let Ok(input) = &call.input {
                self.tell(&Event::Began { call: key, tool: &call.tool, input: input });
            }
            begun.push((call, held));
        }

        let agent = self.agent;
        let parent: &Run<'_> = self;
        let mut results: Vec<Done> = Vec::new();
        if begun.len() == 1 {
            results.push(agent.work(&begun[0].0, begun[0].1, parent));
        } else {
            std::thread::scope(|scope| {
                let mut threads = Vec::new();
                for (call, held) in begun.iter() {
                    threads.push(scope.spawn(move || agent.work(call, *held, parent)));
                }
                for thread in threads {
                    results.push(thread.join().unwrap());
                }
            });
        }

        for ((call, _), done) in begun.iter().zip(results) {
            let (content, is_error) = match done.result {
                Ok(content) => (content, false),
                Err(why) => (why, true),
            };
            let content = agent.clip(content);
            self.record(
                "finish",
                Json::object(vec![
                    ("call", Json::str(&call.key)),
                    ("content", Json::str(&content)),
                    ("is_error", Json::Bool(is_error)),
                    ("used", amount_to_json(done.used)),
                    ("journal", done.journal),
                ]),
                !call.is_repeatable,
            )?;
            self.tell(&Event::Finished { call: &call.key, tool: &call.tool, content: &content, is_error: is_error });
        }
        Ok(())
    }
}

enum Turn {
    Replied,
    /// Other runs hold what this one needs of the shared budget.
    Busy,
    NoRoom(&'static str),
    Failed(ModelError),
}
