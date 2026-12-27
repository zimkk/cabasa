//! Rules on which tool calls run, which wait for a person, and which never run.
//!
//! Every rule that fits a call has a say, and the strictest one wins. So the order of the rules doesn't matter,
//! and a denial can't be undone by another rule. If none fits, the tool's effect decides.

use cabasa_kernel::Verdict;

use crate::json::Json;
use crate::tool::Effect;

/// A test of one field. `None` means that the field isn't there or has another type.
#[derive(Clone, Debug)]
enum Test {
    Equals(Json),
    OneOf(Vec<Json>),
    StartsWith(String),
    EndsWith(String),
    Contains(String),
    Matches(String),
    Under(String),
    AtMost(f64),
    AtLeast(f64),
    Not(Box<Test>),
    All(Vec<Test>),
}

impl Test {
    fn holds(&self, value: Option<&Json>) -> Option<bool> {
        let value = value?;
        match self {
            Test::Equals(other) => Some(value == other),
            Test::OneOf(all) => Some(all.contains(value)),
            Test::StartsWith(part) => Some(value.as_str()?.starts_with(part.as_str())),
            Test::EndsWith(part) => Some(value.as_str()?.ends_with(part.as_str())),
            Test::Contains(part) => Some(value.as_str()?.contains(part.as_str())),
            Test::Matches(pattern) => Some(matches_pattern(pattern, value.as_str()?)),
            Test::Under(folder) => is_under(folder, value.as_str()?),
            Test::AtMost(limit) => Some(value.as_f64()? <= *limit),
            Test::AtLeast(limit) => Some(value.as_f64()? >= *limit),
            Test::Not(test) => Some(!test.holds(Some(value))?),
            Test::All(tests) => {
                let mut total = Some(true);
                for test in tests.iter() {
                    match test.holds(Some(value)) {
                        Some(true) => {}
                        Some(false) => return Some(false),
                        None => total = None,
                    }
                }
                total
            }
        }
    }

    fn parse(json: &Json) -> Result<Test, String> {
        let (name, value) = match json {
            Json::Object(fields) if fields.len() == 1 => (fields[0].0.as_str(), &fields[0].1),
            // Several in one object have to hold together.
            Json::Object(fields) if fields.len() > 1 => {
                let mut all = Vec::new();
                for (name, value) in fields.iter() {
                    all.push(Test::parse(&Json::object(vec![(name.as_str(), value.clone())]))?);
                }
                return Ok(Test::All(all));
            }
            _ => return Err("a test is an object such as {\"equals\": 1}".to_string()),
        };
        let text = || match value.as_str() {
            Some(text) => Ok(text.to_string()),
            None => Err(format!("`{}` needs a string", name)),
        };
        let number = || value.as_f64().ok_or(format!("`{}` needs a number", name));
        match name {
            "equals" => Ok(Test::Equals(value.clone())),
            "one_of" => match value {
                Json::Array(all) => Ok(Test::OneOf(all.clone())),
                _ => Err("`one_of` needs a list".to_string()),
            },
            "starts_with" => Ok(Test::StartsWith(text()?)),
            "ends_with" => Ok(Test::EndsWith(text()?)),
            "contains" => Ok(Test::Contains(text()?)),
            "matches" => Ok(Test::Matches(text()?)),
            "under" => Ok(Test::Under(text()?)),
            "at_most" => Ok(Test::AtMost(number()?)),
            "at_least" => Ok(Test::AtLeast(number()?)),
            "not" => Ok(Test::Not(Box::new(Test::parse(value)?))),
            _ => Err(format!("there is no test `{}`", name)),
        }
    }
}

/// `*` stands for any text, also none.
pub fn matches_pattern(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some((p, t));
            p += 1;
        } else if p < pattern.len() && pattern[p] == text[t] {
            p += 1;
            t += 1;
        } else if let Some((at, from)) = star {
            star = Some((at, from + 1));
            p = at + 1;
            t = from + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// Windows also takes `\` between the parts of a path.
fn slashes(path: &str) -> String {
    if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() }
}

/// Whether a path is in a folder, by its text alone. A path with `..` gets no answer.
fn is_under(folder: &str, path: &str) -> Option<bool> {
    let (folder, path) = (slashes(folder), slashes(path));
    if path.contains('\0') || path.split('/').any(|part| part == "..") {
        return None;
    }
    // On Windows a file has several names: `a.`, `a::$DATA` and `LONGNA~1`, and `C:a` is relative.
    let is_odd = |(i, part): (usize, &str)| {
        part.ends_with(['.', ' ']) && part != "."
            || part.contains('~')
            || part.contains(':') && (i > 0 || part.len() != 2)
    };
    if cfg!(windows) && path.split('/').enumerate().any(is_odd) {
        return None;
    }
    if folder.starts_with('/') != path.starts_with('/') {
        return None;
    }
    let parts = |text: &str| -> Vec<String> {
        text.split('/').filter(|part| !part.is_empty() && *part != ".").map(|part| part.to_string()).collect()
    };
    let (folder, path) = (parts(&folder), parts(&path));
    let is_under =
        |folder: &[String], path: &[String]| path.len() >= folder.len() && path[..folder.len()] == folder[..];
    if is_under(&folder, &path) {
        return Some(true);
    }
    // These systems mostly take upper and lower case for the same, but it depends on the disk.
    let small = |parts: &[String]| -> Vec<String> { parts.iter().map(|part| part.to_lowercase()).collect() };
    if cfg!(any(windows, target_os = "macos")) && is_under(&small(&folder), &small(&path)) {
        return None;
    }
    Some(false)
}

#[derive(Clone, Debug)]
struct Rule {
    tools: String,
    when: Vec<(String, Test)>,
    then: &'static str,
    because: String,
}

/// What a policy says of one call.
#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    /// `allow`, `ask` or `deny`.
    pub verdict: &'static str,
    /// Shown to the approver and to the model.
    pub because: String,
}

impl Decision {
    /// A person decides.
    pub fn ask(because: &str) -> Decision {
        Decision { verdict: "ask", because: because.to_string() }
    }

    /// The call never runs.
    pub fn deny(because: &str) -> Decision {
        Decision { verdict: "deny", because: because.to_string() }
    }

    /// The stricter of two.
    pub(crate) fn and(self, other: Decision) -> Decision {
        let both = name_of(verdict(self.verdict).and(verdict(other.verdict)));
        if both == self.verdict { self } else { other }
    }
}

/// Rules on which tool calls run. docs/policy.md has the format of a policy in a file.
#[derive(Clone, Debug)]
pub struct Policy {
    rules: Vec<Rule>,
    on_read: &'static str,
    on_write: &'static str,
    on_destructive: &'static str,
    max_calls: Vec<(String, u64)>,
}

fn verdict_name(text: &str) -> Result<&'static str, String> {
    match text {
        "allow" => Ok("allow"),
        "ask" => Ok("ask"),
        "deny" => Ok("deny"),
        _ => Err(format!("`{}` isn't allow, ask or deny", text)),
    }
}

pub(crate) fn verdict(name: &str) -> Verdict {
    match name {
        "allow" => Verdict::Allow,
        "ask" => Verdict::Ask,
        _ => Verdict::Deny,
    }
}

impl Policy {
    /// Reading is allowed, and anything else asks a person.
    pub fn new() -> Policy {
        Policy { rules: Vec::new(), on_read: "allow", on_write: "ask", on_destructive: "ask", max_calls: Vec::new() }
    }

    /// Allows only what a rule allows.
    pub fn closed() -> Policy {
        Policy { on_read: "deny", on_write: "deny", on_destructive: "deny", ..Policy::new() }
    }

    fn rule(mut self, tools: &str, then: &'static str) -> Policy {
        self.rules.push(Rule { tools: tools.to_string(), when: Vec::new(), then: then, because: String::new() });
        self
    }

    /// Allows the tools whose names fit a pattern such as `crm_*`.
    pub fn allow(self, tools: &str) -> Policy {
        self.rule(tools, "allow")
    }

    /// A person decides on these tools.
    pub fn ask(self, tools: &str) -> Policy {
        self.rule(tools, "ask")
    }

    /// These tools never run.
    pub fn deny(self, tools: &str) -> Policy {
        self.rule(tools, "deny")
    }

    /// Caps how often one run may start a tool.
    pub fn max_calls(mut self, tool: &str, count: u64) -> Policy {
        self.max_calls.push((tool.to_string(), count));
        self
    }

    /// Reads the format of docs/policy.md. Anything unknown in it is an error, so a typo can't loosen it.
    pub fn parse(text: &str) -> Result<Policy, String> {
        let json = Json::parse(text).map_err(|error| error.to_string())?;
        let fields = match &json {
            Json::Object(fields) => fields,
            _ => return Err("a policy is an object".to_string()),
        };
        let mut policy = Policy::new();
        for (name, value) in fields.iter() {
            match (name.as_str(), value) {
                ("defaults", Json::Object(defaults)) => {
                    for (effect, then) in defaults.iter() {
                        let then = verdict_name(then.as_str().unwrap_or(""))?;
                        match effect.as_str() {
                            "read" => policy.on_read = then,
                            "write" => policy.on_write = then,
                            "destructive" => policy.on_destructive = then,
                            _ => return Err(format!("there is no effect `{}`", effect)),
                        }
                    }
                }
                ("rules", Json::Array(rules)) => {
                    for (i, rule) in rules.iter().enumerate() {
                        policy.rules.push(parse_rule(rule).map_err(|why| format!("rule {}: {}", i + 1, why))?);
                    }
                }
                ("max_calls", Json::Object(caps)) => {
                    for (tool, count) in caps.iter() {
                        let count = count.as_u64().ok_or(format!("max_calls of `{}` needs a whole number", tool))?;
                        policy.max_calls.push((tool.clone(), count));
                    }
                }
                _ => return Err(format!("`{}` is unknown or has the wrong form", name)),
            }
        }
        Ok(policy)
    }

    /// Decides on a call of a tool that this run has started `started` times.
    pub fn decide(&self, tool: &str, effect: Effect, input: &Json, started: u64) -> Decision {
        let mut total: Option<Verdict> = None;
        let mut because = String::new();
        let mut consider = |then: &'static str, why: String| {
            let before = total.map(name_of).unwrap_or("");
            let after = match total {
                None => verdict(then),
                Some(known) => known.and(verdict(then)),
            };
            if name_of(after) != before {
                because = why;
            }
            total = Some(after);
        };
        for (i, rule) in self.rules.iter().enumerate() {
            if !matches_pattern(&rule.tools, tool) {
                continue;
            }
            // Where a test has no answer, a rule that allows doesn't fit, and one that restricts does.
            let unsure = rule.then != "allow";
            if rule.when.iter().all(|(path, test)| test.holds(input.at(path)).unwrap_or(unsure)) {
                let why = if rule.because.is_empty() {
                    format!("rule {} ({} {})", i + 1, rule.then, rule.tools)
                } else {
                    rule.because.clone()
                };
                consider(rule.then, why);
            }
        }
        for (name, count) in self.max_calls.iter() {
            if name.as_str() == tool && started >= *count {
                consider("deny", format!("this run may call {} at most {} times", tool, count));
            }
        }
        match total {
            Some(total) => Decision { verdict: name_of(total), because: because },
            None => {
                let then = match effect {
                    Effect::Read => self.on_read,
                    Effect::Write => self.on_write,
                    Effect::Destructive => self.on_destructive,
                };
                Decision { verdict: then, because: format!("the default for a {} tool", effect.name()) }
            }
        }
    }
}

fn name_of(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Allow => "allow",
        Verdict::Ask => "ask",
        Verdict::Deny => "deny",
    }
}

fn parse_rule(json: &Json) -> Result<Rule, String> {
    let fields = match json {
        Json::Object(fields) => fields,
        _ => return Err("a rule is an object".to_string()),
    };
    let mut rule = Rule { tools: String::new(), when: Vec::new(), then: "", because: String::new() };
    for (name, value) in fields.iter() {
        match (name.as_str(), value) {
            ("tools", Json::Str(tools)) => rule.tools = tools.clone(),
            ("then", Json::Str(then)) => rule.then = verdict_name(then)?,
            ("because", Json::Str(because)) => rule.because = because.clone(),
            ("when", Json::Object(tests)) => {
                for (path, test) in tests.iter() {
                    rule.when.push((path.clone(), Test::parse(test).map_err(|why| format!("{}: {}", path, why))?));
                }
            }
            _ => return Err(format!("`{}` is unknown or has the wrong form", name)),
        }
    }
    if rule.tools.is_empty() || rule.then.is_empty() {
        return Err("a rule needs `tools` and `then`".to_string());
    }
    Ok(rule)
}
