//! What an agent can do.

use std::sync::Arc;

use crate::agent::{Agent, Limits};
use crate::json::Json;
use crate::model::ToolSpec;

/// What running a tool can change. It decides what happens when no rule of the policy fits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Changes nothing, so it can run beside others, and again after a crash.
    Read,
    /// Changes something.
    Write,
    /// Changes something that is hard to undo.
    Destructive,
}

impl Effect {
    /// As a policy file spells it.
    pub fn name(self) -> &'static str {
        match self {
            Effect::Read => "read",
            Effect::Write => "write",
            Effect::Destructive => "destructive",
        }
    }
}

/// What a tool does with its input.
pub type Function = dyn Fn(&Json) -> Result<String, String> + Send + Sync;

#[derive(Clone)]
pub(crate) enum Work {
    Missing,
    Function(Arc<Function>),
    Agent(Arc<Agent>, Limits),
}

/// A tool. Start from `read`, `write` or `destructive`, name its fields, and end with `runs`.
///
/// ```
/// use cabasa::Tool;
///
/// let weather = Tool::read("weather", "Gives a city's weather. Call it for any question about weather.")
///     .text("city", "The city's name")
///     .choice("unit", "The unit", &["celsius", "fahrenheit"])
///     .runs(|input| Ok(format!("18 degrees in {}", input.text("city"))));
/// ```
#[derive(Clone)]
pub struct Tool {
    pub(crate) spec: ToolSpec,
    pub(crate) effect: Effect,
    pub(crate) is_repeatable: bool,
    /// In seconds.
    pub(crate) longest: Option<u64>,
    pub(crate) work: Work,
}

impl Tool {
    fn new(name: &str, description: &str, effect: Effect) -> Tool {
        let schema = Json::object(vec![
            ("type", Json::str("object")),
            ("properties", Json::Object(Vec::new())),
            ("required", Json::Array(Vec::new())),
            ("additionalProperties", Json::Bool(false)),
        ]);
        Tool {
            spec: ToolSpec { name: name.to_string(), description: description.to_string(), schema: schema },
            effect: effect,
            is_repeatable: effect == Effect::Read,
            longest: None,
            work: Work::Missing,
        }
    }

    /// A tool that changes nothing. It runs without asking, unless the policy says otherwise.
    pub fn read(name: &str, description: &str) -> Tool {
        Tool::new(name, description, Effect::Read)
    }

    /// A tool that changes something. A person has to allow each call, unless the policy does.
    pub fn write(name: &str, description: &str) -> Tool {
        Tool::new(name, description, Effect::Write)
    }

    /// A tool that changes something for good. By default it is like `write`, and a policy can tell them apart.
    pub fn destructive(name: &str, description: &str) -> Tool {
        Tool::new(name, description, Effect::Destructive)
    }

    /// Says that running it twice with the same input is the same as once. Then a run that crashed inside it
    /// may repeat it without asking anyone.
    pub fn repeatable(mut self) -> Tool {
        self.is_repeatable = true;
        self
    }

    /// How long the model waits for this tool. After that it gets an error, and the run goes on. The code itself
    /// can't be ended from outside, so it goes on too, and may still take effect. The model is told so.
    pub fn seconds(mut self, longest: u64) -> Tool {
        self.longest = Some(longest);
        self
    }

    /// Adds a field with any JSON Schema.
    pub fn field(mut self, name: &str, schema: Json, is_required: bool) -> Tool {
        if let Json::Object(parts) = &mut self.spec.schema {
            for (key, value) in parts.iter_mut() {
                if key.as_str() == "properties" {
                    value.set(name, schema.clone());
                }
                if key.as_str() == "required" && is_required {
                    if let Json::Array(names) = value {
                        names.push(Json::str(name));
                    }
                }
            }
        }
        self
    }

    fn simple(self, name: &str, kind: &str, description: &str) -> Tool {
        let schema = Json::object(vec![("type", Json::str(kind)), ("description", Json::str(description))]);
        self.field(name, schema, true)
    }

    /// Adds a field for text.
    pub fn text(self, name: &str, description: &str) -> Tool {
        self.simple(name, "string", description)
    }

    /// Adds a field for a whole number.
    pub fn integer(self, name: &str, description: &str) -> Tool {
        self.simple(name, "integer", description)
    }

    /// Adds a field for a number.
    pub fn number(self, name: &str, description: &str) -> Tool {
        self.simple(name, "number", description)
    }

    /// Adds a field for true or false.
    pub fn boolean(self, name: &str, description: &str) -> Tool {
        self.simple(name, "boolean", description)
    }

    /// Adds a field for one of these texts.
    pub fn choice(self, name: &str, description: &str, choices: &[&str]) -> Tool {
        let mut all = Vec::new();
        for choice in choices.iter() {
            all.push(Json::str(choice));
        }
        let schema = Json::object(vec![
            ("type", Json::str("string")),
            ("enum", Json::Array(all)),
            ("description", Json::str(description)),
        ]);
        self.field(name, schema, true)
    }

    /// Lets the model leave out a field that was added before.
    pub fn optional(mut self, name: &str) -> Tool {
        if let Json::Object(parts) = &mut self.spec.schema {
            for (key, value) in parts.iter_mut() {
                if let (true, Json::Array(names)) = (key.as_str() == "required", value) {
                    names.retain(|known| known.as_str() != Some(name));
                }
            }
        }
        self
    }

    /// Replaces the whole schema of its input.
    pub fn schema(mut self, schema: Json) -> Tool {
        self.spec.schema = schema;
        self
    }

    /// The code to run. Its input fits the schema. An `Err` goes to the model as a failed call.
    pub fn runs<F>(mut self, function: F) -> Tool
    where
        F: Fn(&Json) -> Result<String, String> + Send + Sync + 'static,
    {
        self.work = Work::Function(Arc::new(function));
        self
    }

    /// A tool that gives a task to another agent. `share` is the most that each task may use, and it comes out
    /// of the caller's own limits. The other agent's own policy decides on its calls.
    pub fn agent(name: &str, description: &str, agent: Arc<Agent>, share: Limits) -> Tool {
        let mut tool =
            Tool::new(name, description, Effect::Read).text("task", "The whole task, with all it needs to know");
        // Its tools may write, so a crash inside it isn't harmless.
        tool.is_repeatable = agent.is_read_only();
        tool.work = Work::Agent(agent, share);
        tool
    }

    /// As the model sees it.
    pub fn name(&self) -> &str {
        &self.spec.name
    }
}
